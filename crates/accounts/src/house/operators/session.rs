//! Sessions of operators: 30 minutes without use, 12 hours in all, a new secret every hour, at most three at once.
//!
//! A renewal only *offers* a new secret. The old one stays good until the browser has used the new one, so a lost answer
//! signs nobody out. After that the old one works for one more minute; then its return means that somebody has a copy.

use std::time::Duration;

use blance_common::{Ms, OperatorId, Secret, random_base62};
use blance_store::{Conn, StoreError, Tx};
use blance_vault::Domain;
use http::HeaderMap;
use rusqlite::OptionalExtension as _;

use super::OpsPeer;
use super::sign_in::is_own_device;
use crate::people::cookie::{self, SetCookie};
use crate::people::forms::{self, FormError};
use crate::people::lookup::by_hash;
use crate::people::session::{SessionSecret, new_secret, read_secret};
use crate::{Accounts, Actor, Entry, Operator, OpsVisit, SessionId, audit};

const IDLE: Duration = Duration::from_secs(30 * 60);
const LIFE: Duration = Duration::from_secs(12 * 60 * 60);
const RENEW: Duration = Duration::from_secs(60 * 60);
const GRACE: Duration = Duration::from_secs(60);
/// An offer that nobody took is repeated after this time.
const OFFER_AGAIN: Duration = Duration::from_secs(300);
/// "Last seen" is not written more often.
const TOUCH: Duration = Duration::from_secs(60);
const MOST: u32 = 3;

fn session_cookie(secret: &SessionSecret) -> SetCookie {
    cookie::set_strict(cookie::OPERATOR, secret.expose(), None)
}

/// Makes a session. The oldest ones end when there would be more than three.
pub(super) fn open(tx: &Tx, operator: Operator, peer: &OpsPeer) -> Result<(OpsVisit, SetCookie), StoreError> {
    let (id, secret, now) = (random_base62(22), new_secret(), tx.now());
    tx.prepare_cached(
        "INSERT INTO operator_sessions (id, operator_id, cur_hash, created_at, rotated_at, last_seen_at, expires_at,
                                        auth_at, tailnet_ip, tailnet_login, user_agent)
         VALUES (?1, ?2, ?3, ?4, ?4, ?4, ?5, ?4, ?6, ?7, ?8)",
    )?
    .execute((
        &id,
        operator.row,
        tx.vault().mac(Domain::Session, hashed(&secret).expose().as_bytes()),
        now,
        now.plus(LIFE),
        &peer.ip,
        &peer.login,
        &peer.user_agent,
    ))?;
    tx.prepare_cached(
        "UPDATE operator_sessions SET ended_at = ?2, end_reason = 'replaced' WHERE id IN
         (SELECT id FROM operator_sessions WHERE operator_id = ?1 AND ended_at IS NULL
          ORDER BY created_at DESC, rowid DESC LIMIT -1 OFFSET ?3)",
    )?
    .execute((operator.row, now, MOST))?;
    Ok((visit(operator, SessionId(id), now, peer), session_cookie(&secret)))
}

fn visit(operator: Operator, session: SessionId, auth_at: Ms, peer: &OpsPeer) -> OpsVisit {
    OpsVisit {
        operator,
        session,
        auth_at,
        tailnet_ip: peer.ip.clone(),
        tailnet_login: peer.login.clone(),
        set_cookies: Vec::new(),
    }
}

/// Ends the sessions of an operator, all or all but one, and every sign-in that is not finished yet. Returns how many
/// sessions ended.
pub(super) fn end_all(tx: &Tx, operator: OperatorId, except: Option<&str>, why: &str) -> Result<u32, StoreError> {
    tx.prepare_cached("DELETE FROM sign_in_challenges WHERE subject = 'operator' AND subject_id = ?1")?
        .execute([operator])?;
    let sql = "UPDATE operator_sessions SET ended_at = ?3, end_reason = ?4
               WHERE operator_id = ?1 AND ended_at IS NULL AND id IS NOT ?2";
    let ended = tx.prepare_cached(sql)?.execute((operator, except, tx.now(), why))?;
    Ok(u32::try_from(ended).unwrap_or(u32::MAX))
}

/// After a restore: ends every session that is still open.
pub(crate) fn end_for_everybody(tx: &Tx, why: &str) -> Result<usize, StoreError> {
    let sql = "UPDATE operator_sessions SET ended_at = ?1, end_reason = ?2 WHERE ended_at IS NULL";
    Ok(tx.execute(sql, (tx.now(), why))?)
}

/// The operator behind a page, as their row says it now. `None`: the session has ended since, or they were switched off.
pub(super) fn still_here(c: &Conn, visit: &OpsVisit) -> Result<Option<Operator>, StoreError> {
    let sql = "SELECT EXISTS (SELECT 1 FROM operator_sessions
                              WHERE id = ?1 AND operator_id = ?2 AND ended_at IS NULL AND expires_at > ?3)";
    let values = (visit.session.as_str(), visit.operator.row, c.now());
    let lives: bool = c.prepare_cached(sql)?.query_row(values, |r| r.get(0))?;
    if lives { Operator::load(c, visit.operator.row) } else { Ok(None) }
}

/// Hashed with this word, so that no secret of a customer's session passes here.
fn hashed(secret: &SessionSecret) -> Secret<String> {
    Secret::new(format!("operator|{}", secret.expose()))
}

/// Whose the form token is.
fn owner(visit: &OpsVisit) -> String {
    format!("operator|{}", visit.session.as_str())
}

/// Which of the three secrets of a session came.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Which {
    Current,
    Next,
    Previous,
}

struct Found {
    id: String,
    operator: OperatorId,
    which: Which,
    hash: [u8; 32],
    previous_until: Option<Ms>,
    rotated_at: Ms,
    last_seen_at: Ms,
    expires_at: Ms,
    auth_at: Ms,
    login: Option<String>,
}

impl Found {
    fn look(c: &Conn, secret: &SessionSecret) -> Result<Option<Self>, StoreError> {
        let sql = "SELECT id, operator_id, cur_hash = ?1, next_hash IS ?1, prev_until, rotated_at, last_seen_at,
                          expires_at, auth_at, tailnet_login FROM operator_sessions
                   WHERE (cur_hash = ?1 OR next_hash = ?1 OR prev_hash = ?1) AND ended_at IS NULL";
        let mut statement = c.prepare_cached(sql)?;
        by_hash(c, Domain::Session, &hashed(secret), |hash| {
            let read = |r: &rusqlite::Row<'_>| {
                let which = match (r.get(2)?, r.get(3)?) {
                    (true, _) => Which::Current,
                    (_, true) => Which::Next,
                    _ => Which::Previous,
                };
                Ok(Self {
                    id: r.get(0)?,
                    operator: r.get(1)?,
                    which,
                    hash,
                    previous_until: r.get(4)?,
                    rotated_at: r.get(5)?,
                    last_seen_at: r.get(6)?,
                    expires_at: r.get(7)?,
                    auth_at: r.get(8)?,
                    login: r.get(9)?,
                })
            };
            Ok(statement.query_row([hash], read).optional()?)
        })
    }

    /// Why the session is over although nobody has ended it.
    fn over(&self, now: Ms, peer: &OpsPeer) -> Option<&'static str> {
        if now >= self.expires_at || now.since(self.last_seen_at) >= IDLE {
            Some("expired")
        } else if self.which == Which::Previous && self.previous_until.is_none_or(|until| now > until) {
            Some("token_reuse")
        } else if self.login != peer.login {
            Some("other_user")
        } else {
            None
        }
    }
}

impl Accounts {
    /// Who is behind a request at the operators' door. `None`: sign in. Put `set_cookies` into the answer.
    pub async fn ops_visit(&self, headers: &HeaderMap, peer: &OpsPeer) -> Result<Option<OpsVisit>, StoreError> {
        let secret = cookie::read(headers, cookie::OPERATOR).and_then(read_secret);
        let Some(secret) = secret else { return Ok(None) };
        let found = self
            .store()
            .read(move |c| {
                let Some(found) = Found::look(c, &secret)? else { return Ok::<_, StoreError>(None) };
                let operator = Operator::load(c, found.operator)?;
                let sql = "SELECT tailnet_login FROM operators WHERE id = ?1";
                let fixed: Option<String> = c.prepare_cached(sql)?.query_row([found.operator], |r| r.get(0))?;
                Ok(operator.map(|operator| (found, operator, fixed, c.now())))
            })
            .await?;
        let Some((found, operator, fixed, now)) = found else { return Ok(None) };
        let over = found.over(now, peer).or_else(|| {
            let is_own = is_own_device(fixed.as_deref(), peer, self.config.allow_tagged);
            (!is_own).then_some("other_user")
        });
        let mut visit = visit(operator, SessionId(found.id.clone()), found.auth_at, peer);
        if let Some(why) = over {
            self.end_ops_session(visit, why).await?;
            return Ok(None);
        }
        let is_due = found.which == Which::Current && now.since(found.rotated_at) >= RENEW;
        if found.which == Which::Next || is_due || now.since(found.last_seen_at) >= TOUCH {
            let offered = self.store().write(move |tx| keep(tx, &found, is_due)).await?;
            visit.set_cookies.extend(offered.as_ref().map(session_cookie));
        }
        Ok(Some(visit))
    }

    async fn end_ops_session(&self, visit: OpsVisit, why: &'static str) -> Result<(), StoreError> {
        self.store()
            .write(move |tx| {
                let sql =
                    "UPDATE operator_sessions SET ended_at = ?2, end_reason = ?3 WHERE id = ?1 AND ended_at IS NULL";
                let ended = tx.prepare_cached(sql)?.execute((visit.session.as_str(), tx.now(), why))?;
                if ended == 1 && why != "expired" {
                    let name = visit.operator.name.clone();
                    let mut entry = Entry::new(Actor::Operator(&visit), "operator.session_ended", ("operator", &name));
                    entry.after = Some(serde_json::json!({"why": why}));
                    audit(tx, &entry)?;
                }
                Ok(())
            })
            .await
    }

    /// The hidden field `_csrf` for the forms of this session.
    pub fn ops_form_token(&self, visit: &OpsVisit) -> String {
        forms::token(&self.store.vault(), &owner(visit))
    }

    /// Checks a form of a signed-in operator: where it comes from, and its token.
    pub fn check_ops_form(&self, visit: &OpsVisit, headers: &HeaderMap, token: &str) -> Result<(), FormError> {
        self.check_ops_source(headers)?;
        forms::check_token(&self.store.vault(), &owner(visit), token)
    }

    /// Checks a form before the sign-in, which has no token yet: whether it was sent from a page of the operators' door.
    pub fn check_ops_source(&self, headers: &HeaderMap) -> Result<(), FormError> {
        forms::check_source(headers, &self.config.ops)
    }
}

/// Takes the new secret as the current one, offers one when it is time, and writes when the session was seen.
fn keep(tx: &Tx, found: &Found, is_due: bool) -> Result<Option<SessionSecret>, StoreError> {
    let now = tx.now();
    if found.which == Which::Next {
        // Another request of the same page may have done it a moment ago. Then nothing matches here.
        let sql = "UPDATE operator_sessions SET prev_hash = cur_hash, cur_hash = next_hash, next_hash = NULL,
                          next_at = NULL, prev_until = ?3, rotated_at = ?4 WHERE id = ?1 AND next_hash = ?2";
        tx.prepare_cached(sql)?.execute((&found.id, found.hash, now.plus(GRACE), now))?;
    }
    tx.prepare_cached("UPDATE operator_sessions SET last_seen_at = max(last_seen_at, ?2) WHERE id = ?1")?
        .execute((&found.id, now))?;
    if !is_due {
        return Ok(None);
    }
    let secret = new_secret();
    let hash = tx.vault().mac(Domain::Session, hashed(&secret).expose().as_bytes());
    let sql = "UPDATE operator_sessions SET next_hash = ?2, next_at = ?3
               WHERE id = ?1 AND ended_at IS NULL AND cur_hash = ?5 AND (next_hash IS NULL OR next_at < ?4)";
    let offered = tx.prepare_cached(sql)?.execute((&found.id, hash, now, now.minus(OFFER_AGAIN), found.hash))?;
    Ok((offered == 1).then_some(secret))
}
