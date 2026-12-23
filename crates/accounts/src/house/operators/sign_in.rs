//! Name and password, then always a code (accounts.md 7.1). Between the two there is no session, only a ticket.

use std::time::Duration;

use blance_common::{OperatorId, Secret};
use blance_shapes::Notice;
use blance_store::names::{OperatorState, SignInMethod, Subject};
use blance_store::outbox::{self, To};
use blance_store::throttles::{self, Rule};
use blance_store::{Conn, StoreError, Tx, places};
use blance_vault::{Domain, Purpose};
use http::HeaderMap;
use rusqlite::OptionalExtension as _;

use super::act::{Acting, Told};
use super::{OpsPeer, session};
use crate::house::OpsError;
use crate::people::cookie::{self, SetCookie};
use crate::people::factor::{self, Checked};
use crate::people::hashing::{Line, Typed, Verdict};
use crate::people::lookup::For;
use crate::people::session::read_secret;
use crate::people::stranger;
use crate::{Accounts, Actor, Entry, Operator, OpsVisit, audit};

/// 5 wrong passwords for one name in a quarter of an hour, then a quarter of an hour of waiting.
const WRONG: Rule = Rule { most: 5, window: Duration::from_secs(900), block: Duration::from_secs(900) };
/// How long the code may take.
const TICKET_LIFE: Duration = Duration::from_secs(300);
/// Setting up a second factor takes longer: an app has to be found first.
const SETUP_LIFE: Duration = Duration::from_secs(1_800);
const TRIES: u32 = 5;

/// A sign-in that is not finished yet. It opens the page for the code, or the page that sets up the second factor.
#[derive(Clone, Debug)]
pub struct Ticket(Secret<String>);

/// What the password led to.
#[derive(Debug)]
pub enum OpsSignIn {
    /// Ask for the code.
    Code(Ticket),
    /// There is no second factor: only the page that sets it up works.
    SetUp(Ticket),
    /// The same for a wrong password and an unknown name.
    Wrong,
    Wait(Duration),
}

/// A new session.
#[derive(Clone, Debug)]
pub struct SignedIn {
    /// The answer must set these.
    pub set_cookies: Vec<SetCookie>,
    /// Set when a recovery code was used: how many are left.
    pub recovery_left: Option<u32>,
}

impl Ticket {
    pub(super) fn make(tx: &Tx, operator: OperatorId, life: Duration) -> Result<Self, StoreError> {
        let secret = stranger::new_secret();
        tx.prepare_cached(
            "INSERT INTO sign_in_challenges (secret_hash, subject, subject_id, created_at, expires_at)
             VALUES (?1, 'operator', ?2, ?3, ?4)",
        )?
        .execute((For::Ticket.hash(tx, &secret), operator, tx.now(), tx.now().plus(life)))?;
        Ok(Self(secret))
    }

    /// Keeps it in the browser: the answer must set this.
    pub fn set_cookie(&self) -> SetCookie {
        cookie::set_strict(cookie::STRANGER, self.0.expose(), Some(SETUP_LIFE))
    }

    /// The ticket in a request.
    pub fn read(headers: &HeaderMap) -> Option<Self> {
        cookie::read(headers, cookie::STRANGER).and_then(read_secret).map(Self)
    }

    /// Whose ticket it is, while it is good.
    pub(super) fn operator(&self, c: &Conn) -> Result<Option<OperatorId>, StoreError> {
        // An open invitation means that somebody else is to set the password first.
        let sql = "SELECT s.subject_id FROM sign_in_challenges s JOIN operators o ON o.id = s.subject_id
                   WHERE s.secret_hash = ?1 AND s.subject = 'operator' AND s.expires_at > ?2 AND s.tries < ?3
                   AND o.state <> 'off' AND o.password_enc IS NOT NULL AND o.invite_hash IS NULL";
        let mut statement = c.prepare_cached(sql)?;
        For::Ticket.find(c, &self.0, |hash| Ok(statement.query_row((hash, c.now(), TRIES), |r| r.get(0)).optional()?))
    }

    pub(super) fn count_wrong(&self, tx: &Tx) -> Result<(), StoreError> {
        self.each(tx, "UPDATE sign_in_challenges SET tries = tries + 1 WHERE secret_hash = ?1")
    }

    pub(super) fn forget(&self, tx: &Tx) -> Result<(), StoreError> {
        self.each(tx, "DELETE FROM sign_in_challenges WHERE secret_hash = ?1")
    }

    fn each(&self, tx: &Tx, sql: &str) -> Result<(), StoreError> {
        let mut statement = tx.prepare_cached(sql)?;
        For::Ticket.find(tx, &self.0, |hash| Ok((statement.execute([hash])? > 0).then_some(())))?;
        Ok(())
    }
}

/// What the table says about a name.
struct Known {
    row: OperatorId,
    name: String,
    password: Option<Secret<String>>,
    login: Option<String>,
    state: OperatorState,
}

impl Accounts {
    /// Checks name and password. One hash is computed in every case, so that the time tells nothing about the name.
    pub async fn ops_sign_in(
        &self,
        name: &str,
        password: Secret<String>,
        peer: &OpsPeer,
    ) -> Result<OpsSignIn, OpsError> {
        let name = name.trim().to_lowercase();
        let bucket = self.name_bucket(&name);
        let asked = bucket.clone();
        let (wait, known) = self
            .store()
            .read(move |c| {
                let wait = throttles::get(c, &asked)?.and_then(|t| t.wait(c.now()));
                Ok::<_, StoreError>((wait, known(c, &name)?))
            })
            .await?;
        if let Some(wait) = wait {
            return Ok(OpsSignIn::Wait(wait));
        }
        let stored = known.as_ref().and_then(|k| k.password.clone());
        let typed = Typed::new(password.expose());
        let verdict = self.people.hashing.check(Line::Operators, stored, typed).await?;
        let known = known.filter(|k| verdict != Verdict::Wrong && k.state != OperatorState::Off);
        let (peer, allow_tagged) = (peer.clone(), self.config.allow_tagged);
        self.store()
            .write(move |tx| {
                let Some(known) = known else {
                    throttles::fail(tx, &bucket, WRONG)?;
                    return Ok(Ok(OpsSignIn::Wrong));
                };
                throttles::clear(tx, &bucket)?;
                if !is_own_device(known.login.as_deref(), &peer, allow_tagged) {
                    let mut entry = Entry::new(Actor::System("sign-in"), "operator.refused", ("operator", &known.name));
                    entry.after =
                        Some(serde_json::json!({"why": "another user of the private network", "ip": peer.ip}));
                    audit(tx, &entry)?;
                    return Ok(Err(OpsError::refused("This device belongs to another user of the private network.")));
                }
                Ok(Ok(if factor::is_on(tx, Subject::Operator, known.row.0)? {
                    OpsSignIn::Code(Ticket::make(tx, known.row, TICKET_LIFE)?)
                } else {
                    OpsSignIn::SetUp(Ticket::make(tx, known.row, SETUP_LIFE)?)
                }))
            })
            .await
            .unwrap_or_else(|error: StoreError| Err(error.into()))
    }

    /// Checks the code from the app, or a recovery code, and opens the session.
    pub async fn ops_sign_in_code(&self, ticket: &Ticket, code: &str, peer: &OpsPeer) -> Result<SignedIn, OpsError> {
        let (ticket, code, peer) = (ticket.clone(), Secret::new(code.trim().to_owned()), peer.clone());
        self.store()
            .write(move |tx| {
                let Some(row) = ticket.operator(tx)? else { return Ok(Err(OpsError::SignedOut)) };
                let Some(operator) = Operator::load(tx, row)? else { return Ok(Err(OpsError::SignedOut)) };
                let left = match factor::check(tx, Subject::Operator, row.0, code.expose(), None)? {
                    Checked::Right(SignInMethod::PasswordRecovery) => {
                        Some(factor::recovery_codes_left(tx, Subject::Operator, row.0)?)
                    }
                    Checked::Right(_) => None,
                    Checked::Wait(wait) => return Ok(Err(OpsError::Wait(wait))),
                    Checked::OnlyRecovery => return Ok(Err(OpsError::OnlyRecovery)),
                    Checked::Wrong { .. } => {
                        ticket.count_wrong(tx)?;
                        return Ok(Err(OpsError::WrongCode));
                    }
                };
                ticket.forget(tx)?;
                let (visit, signed_in) = open_session(tx, operator, &peer)?;
                let name = visit.operator.name.clone();
                let what = Told::new(serde_json::json!({"recovery_code": left.is_some()}));
                let logged = Acting::Operator { visit, step: None };
                logged.log(tx, "operator.signed_in", ("operator", &name), what).map_err(store_error)?;
                Ok(Ok(SignedIn { recovery_left: left, ..signed_in }))
            })
            .await
            .unwrap_or_else(|error: StoreError| Err(error.into()))
    }

    /// Names are hashed, because also names that do not exist get a bucket.
    fn name_bucket(&self, name: &str) -> String {
        let hash = self.store().vault().mac(Domain::TypedName, format!("operator|{name}").as_bytes());
        format!("ops-name:{}", data_encoding::HEXLOWER.encode(&hash[..16]))
    }
}

fn store_error(error: OpsError) -> StoreError {
    match error {
        OpsError::Store(error) => error,
        other => StoreError::Io(other.to_string()),
    }
}

fn known(c: &Conn, name: &str) -> Result<Option<Known>, StoreError> {
    let sql = "SELECT id, password_enc, tailnet_login, state FROM operators WHERE name = ?1";
    let read = |r: &rusqlite::Row<'_>| Ok((r.get(0)?, r.get::<_, Option<Vec<u8>>>(1)?, r.get(2)?, r.get(3)?));
    let Some((row, sealed, login, state)) = c.prepare_cached(sql)?.query_row([name], read).optional()? else {
        return Ok(None);
    };
    let place = places::operator_password(row);
    let password = sealed.map(|sealed| c.open_sealed_text(Purpose::Customer, &place, &sealed)).transpose()?;
    Ok(Some(Known { row, name: name.to_owned(), password, login, state }))
}

/// The extra lock of accounts.md 7.2. An operator without a fixed login may come from any device of the private network.
pub(super) fn is_own_device(fixed: Option<&str>, peer: &OpsPeer, allow_tagged: bool) -> bool {
    match (fixed, peer.login.as_deref()) {
        (None, _) => true,
        (Some(fixed), Some(login)) => fixed.eq_ignore_ascii_case(login),
        (Some(_), None) => allow_tagged,
    }
}

/// Opens a session and tells the operators about it.
pub(super) fn open_session(tx: &Tx, operator: Operator, peer: &OpsPeer) -> Result<(OpsVisit, SignedIn), StoreError> {
    let (visit, cookie) = session::open(tx, operator, peer)?;
    tx.prepare_cached("UPDATE operators SET last_sign_in_at = ?2 WHERE id = ?1")?
        .execute((visit.operator.row, tx.now()))?;
    let place = peer.login.as_ref().map_or_else(|| peer.ip.clone(), |login| format!("{} ({login})", peer.ip));
    let notice = Notice::OperatorSignedIn { name: visit.operator.name.clone(), place };
    outbox::push(tx, To::Operators, &notice, &format!("operator:{}", visit.session.as_str()))?;
    Ok((visit, SignedIn { set_cookies: vec![cookie, cookie::clear(cookie::STRANGER)], recovery_left: None }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fixed_login_must_come_back_and_a_tag_needs_permission() {
        let peer = |login: Option<&str>| OpsPeer {
            ip: "100.64.0.9".to_owned(),
            login: login.map(str::to_owned),
            user_agent: String::new(),
        };
        assert!(is_own_device(None, &peer(None), false) && is_own_device(None, &peer(Some("x")), false));
        assert!(is_own_device(Some("Ayu@example.com"), &peer(Some("ayu@example.com")), false));
        assert!(!is_own_device(Some("ayu@example.com"), &peer(Some("dewi@example.com")), true));
        assert!(!is_own_device(Some("ayu@example.com"), &peer(None), false));
        assert!(is_own_device(Some("ayu@example.com"), &peer(None), true));
    }
}
