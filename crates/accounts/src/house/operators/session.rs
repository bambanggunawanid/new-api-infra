//! Sessions of operators: 30 minutes without use, 12 hours in all, a new secret every hour, at most three at once.
//!
//! A renewal only *offers* a new secret. The old one stays good until the browser has used the new one, so a lost answer
//! signs nobody out. After that the old one works for one more minute; then its return means that somebody has a copy.

use std::time::Duration;

use blance_common::{Ms, OperatorId, Secret, random_base62, random_bytes};
use blance_store::{Conn, StoreError, Tx};
use blance_vault::{Domain, same};
use data_encoding::BASE64URL_NOPAD;
use http::{HeaderMap, header};
use rusqlite::OptionalExtension as _;

use super::sign_in::is_own_device;
use super::{OPS_COOKIE, OpsPeer};
use crate::people::cookie::SetCookie;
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

/// The value of a cookie in a request.
pub(super) fn cookie(headers: &HeaderMap, name: &str) -> Option<Secret<String>> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|line| line.to_str().ok())
        .flat_map(|line| line.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find(|(key, value)| *key == name && value.len() == 43)
        .map(|(_, value)| Secret::new(value.to_owned()))
}

/// Ends with the browser; the server's own limits count.
pub(super) fn set_cookie(name: &str, value: &Secret<String>) -> String {
    format!("{name}={}; Path=/; Secure; HttpOnly; SameSite=Strict", value.expose())
}

fn new_value() -> Secret<String> {
    Secret::new(BASE64URL_NOPAD.encode(&random_bytes::<32>()))
}

/// Makes a session. The oldest ones end when there would be more than three.
pub(super) fn open(tx: &Tx, operator: Operator, peer: &OpsPeer) -> Result<(OpsVisit, Secret<String>), StoreError> {
    let (id, value, now) = (random_base62(22), new_value(), tx.now());
    tx.prepare_cached(
        "INSERT INTO operator_sessions (id, operator_id, cur_hash, created_at, rotated_at, last_seen_at, expires_at,
                                        auth_at, tailnet_ip, tailnet_login, user_agent)
         VALUES (?1, ?2, ?3, ?4, ?4, ?4, ?5, ?4, ?6, ?7, ?8)",
    )?
    .execute((
        &id,
        operator.row,
        tx.vault().mac(Domain::Session, hashed(&value).as_bytes()),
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
    Ok((visit(operator, SessionId(id), now, peer), value))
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

/// The operator behind a page, as their row says it now. `None`: the session has ended since, or they were switched off.
pub(super) fn still_here(c: &Conn, visit: &OpsVisit) -> Result<Option<Operator>, StoreError> {
    let sql = "SELECT EXISTS (SELECT 1 FROM operator_sessions
                              WHERE id = ?1 AND operator_id = ?2 AND ended_at IS NULL AND expires_at > ?3)";
    let values = (visit.session.as_str(), visit.operator.row, c.now());
    let lives: bool = c.prepare_cached(sql)?.query_row(values, |r| r.get(0))?;
    if lives { Operator::load(c, visit.operator.row) } else { Ok(None) }
}

fn hashed(value: &Secret<String>) -> String {
    format!("operator|{}", value.expose())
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
    fn look(c: &Conn, value: &Secret<String>) -> Result<Option<Self>, StoreError> {
        let sql = "SELECT id, operator_id, cur_hash = ?1, next_hash IS ?1, prev_until, rotated_at, last_seen_at,
                          expires_at, auth_at, tailnet_login FROM operator_sessions
                   WHERE (cur_hash = ?1 OR next_hash = ?1 OR prev_hash = ?1) AND ended_at IS NULL";
        for hash in c.vault().macs(Domain::Session, hashed(value).as_bytes()) {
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
            let found = c.prepare_cached(sql)?.query_row([hash], read).optional()?;
            if found.is_some() {
                return Ok(found);
            }
        }
        Ok(None)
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
        let Some(value) = cookie(headers, OPS_COOKIE) else { return Ok(None) };
        let found = self
            .store()
            .read(move |c| {
                let Some(found) = Found::look(c, &value)? else { return Ok::<_, StoreError>(None) };
                let operator = Operator::load(c, found.operator)?;
                let sql = "SELECT tailnet_login FROM operators WHERE id = ?1";
                let fixed: Option<String> = c.prepare_cached(sql)?.query_row([found.operator], |r| r.get(0))?;
                Ok(operator.map(|operator| (found, operator, fixed, c.now())))
            })
            .await?;
        let Some((found, operator, fixed, now)) = found else { return Ok(None) };
        let over = found.over(now, peer).or_else(|| {
            let is_own = is_own_device(fixed.as_deref(), peer, self.house.config.allow_tagged);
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
            visit.set_cookies.extend(offered.map(|value| SetCookie::written(set_cookie(OPS_COOKIE, &value))));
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
        let hash = self.store().vault().mac(Domain::Csrf, format!("operator|{}", visit.session.as_str()).as_bytes());
        BASE64URL_NOPAD.encode(&hash)
    }

    /// Whether a POST comes from our own page of this session: its source and its token. `false`: answer 403.
    pub fn check_ops_form(&self, visit: &OpsVisit, headers: &HeaderMap, token: &str) -> bool {
        let text = format!("operator|{}", visit.session.as_str());
        let is_right = self
            .store()
            .vault()
            .macs(Domain::Csrf, text.as_bytes())
            .any(|hash| same(BASE64URL_NOPAD.encode(&hash).as_bytes(), token.as_bytes()));
        check_ops_form(headers, &self.house.config.ops) && is_right
    }
}

/// Whether the browser says that a request comes from a page of this door (accounts.md 4.7). For forms before the
/// sign-in, which have no token yet.
pub fn check_ops_form(headers: &HeaderMap, door: &blance_common::Origin) -> bool {
    let text = |name: &str| headers.get(name).map(|value| value.to_str().unwrap_or("?"));
    let (origin, site) = (text("origin"), text("sec-fetch-site"));
    let expected = door.at("/");
    origin.is_none_or(|origin| origin == expected.trim_end_matches('/'))
        && site.is_none_or(|site| site == "same-origin")
        && (origin.is_some() || site.is_some())
}

/// Takes the new secret as the current one, offers one when it is time, and writes when the session was seen.
fn keep(tx: &Tx, found: &Found, is_due: bool) -> Result<Option<Secret<String>>, StoreError> {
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
    let value = new_value();
    let hash = tx.vault().mac(Domain::Session, hashed(&value).as_bytes());
    let sql = "UPDATE operator_sessions SET next_hash = ?2, next_at = ?3
               WHERE id = ?1 AND ended_at IS NULL AND cur_hash = ?5 AND (next_hash IS NULL OR next_at < ?4)";
    let offered = tx.prepare_cached(sql)?.execute((&found.id, hash, now, now.minus(OFFER_AGAIN), found.hash))?;
    Ok((offered == 1).then_some(value))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headers(list: &[(&'static str, &str)]) -> HeaderMap {
        list.iter().map(|(k, v)| (http::HeaderName::from_static(k), v.parse().unwrap())).collect()
    }

    #[test]
    fn a_cookie_is_found_among_others_and_must_have_its_length() {
        let value = "v".repeat(43);
        let all = headers(&[("cookie", &format!("theme=dark; __Host-ops={value}; x=1"))]);
        assert_eq!(cookie(&all, OPS_COOKIE).unwrap().expose(), &value);
        assert!(cookie(&headers(&[("cookie", "__Host-ops=short")]), OPS_COOKIE).is_none());
        assert!(cookie(&headers(&[("cookie", &format!("my__Host-ops={value}"))]), OPS_COOKIE).is_none());
        let set = set_cookie(OPS_COOKIE, &Secret::new(value));
        assert!(set.ends_with("; Path=/; Secure; HttpOnly; SameSite=Strict"));
    }

    #[test]
    fn a_form_must_come_from_our_own_page() {
        let door = blance_common::Origin::parse("https://ops.example.ts.net:8443").unwrap();
        let ours = "https://ops.example.ts.net:8443";
        for (origin, site, passes) in [
            (Some(ours), Some("same-origin"), true),
            (Some(ours), None, true),
            (None, Some("same-origin"), true),
            (None, None, false),
            (Some(ours), Some("same-site"), false),
            (None, Some("none"), false),
            (Some("https://ops.example.ts.net"), Some("same-origin"), false),
            (Some("null"), Some("same-origin"), false),
            (Some("https://evil.example"), None, false),
        ] {
            let list = [("origin", origin), ("sec-fetch-site", site)];
            let list: Vec<_> = list.into_iter().filter_map(|(k, v)| v.map(|v| (k, v))).collect();
            assert_eq!(check_ops_form(&headers(&list), &door), passes, "{origin:?} {site:?}");
        }
    }
}
