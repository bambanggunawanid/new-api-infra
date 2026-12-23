//! The table `sessions`: one row per signed-in browser.
//!
//! Once a day a browser gets a new secret. The old one stays right until the new one has been seen, so an answer that is
//! lost on the way signs nobody out. After that the old one works for a minute more, for requests that were under way;
//! seen later than that, somebody has copied it, and the session ends (35-security.md 6).
//!
//! Somebody with a copy could also take every new secret and never use one, so that the owner never gets one and nothing is
//! noticed. That is why untaken offers are counted. An honest browser takes the next one after a lost answer.

use std::time::Duration;

use blance_common::{Ms, Network, Secret, UserId, random_base62, random_bytes};
use blance_store::names::SignInMethod;
use blance_store::{Conn, StoreError, Tx, signals};
use blance_vault::Domain;
use data_encoding::BASE64URL_NOPAD;
use rusqlite::OptionalExtension as _;

use super::lookup;
use crate::SessionId;

const DAY: Duration = Duration::from_secs(24 * 60 * 60);
/// Without a visit.
pub const IDLE: Duration = Duration::from_secs(14 * 24 * 60 * 60);
/// In any case, and so long the browser keeps the cookie.
pub const ABSOLUTE: Duration = Duration::from_secs(30 * 24 * 60 * 60);
/// How long the old secret works once the new one was seen.
const GRACE: Duration = Duration::from_secs(60);
/// So long an offer stands before another one may replace it.
const OFFER: Duration = Duration::from_secs(5 * 60);
/// So many offers in a row that nobody took, and a secret that should have been replaced a day ago: it is a copy.
const UNTAKEN: u32 = 10;
/// PAR-033: sessions of one account. The one that was not used for the longest time ends.
const MOST: u32 = 20;

/// Why a session ended: `sessions.end_reason`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EndReason {
    SignedOut,
    Expired,
    /// More than twenty.
    Replaced,
    Password,
    TokenReuse,
    /// The second factor was turned on or off.
    SecondFactor,
    Frozen,
    Closed,
    /// The old address was restored.
    EmailRestored,
}

impl EndReason {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::SignedOut => "signed_out",
            Self::Expired => "expired",
            Self::Replaced => "replaced",
            Self::Password => "password",
            Self::TokenReuse => "token_reuse",
            Self::SecondFactor => "second_factor",
            Self::Frozen => "frozen",
            Self::Closed => "closed",
            Self::EmailRestored => "email_restored",
        }
    }
}

/// The value of the cookie.
pub(crate) type SessionSecret = Secret<String>;

pub(crate) fn read_secret(value: &str) -> Option<SessionSecret> {
    let fits = value.len() == 43 && value.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    fits.then(|| Secret::new(value.to_owned()))
}

pub(crate) fn new_secret() -> SessionSecret {
    Secret::new(BASE64URL_NOPAD.encode(&random_bytes::<32>()))
}

fn hash(tx: &Tx, secret: &SessionSecret) -> [u8; 32] {
    tx.vault().mac(Domain::Session, secret.expose().as_bytes())
}

/// A session as its secret finds it.
#[derive(Clone, Debug)]
pub(crate) struct Found {
    pub id: String,
    pub user: UserId,
    pub auth_at: Ms,
    pub last_seen_at: Ms,
    pub state: Standing,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Standing {
    /// Nothing to do.
    Live,
    /// The offered secret is used for the first time.
    Confirms,
    /// It is time for a new secret.
    WantsNew,
    Expired,
    /// A secret that was replaced long ago, or one whose copy takes all the new ones.
    Reused,
    Ended,
}

/// Looks a session up. Changes nothing.
pub(crate) fn find(c: &Conn, secret: &SessionSecret) -> Result<Option<Found>, StoreError> {
    let mut statement = c.prepare_cached(
        "SELECT id, user_id, auth_at, last_seen_at, rotated_at, expires_at, ended_at IS NOT NULL, cur_hash = ?1,
                next_hash IS ?1, coalesce(prev_until, 0), next_hash IS NULL OR next_at < ?2, offers
         FROM sessions WHERE cur_hash = ?1 OR next_hash = ?1 OR prev_hash = ?1",
    )?;
    let now = c.now();
    lookup::by_hash(c, Domain::Session, secret, |hash| {
        let read = |r: &rusqlite::Row<'_>| {
            let (last_seen_at, rotated_at, expires_at): (Ms, Ms, Ms) = (r.get(3)?, r.get(4)?, r.get(5)?);
            let (ended, is_current, is_next): (bool, bool, bool) = (r.get(6)?, r.get(7)?, r.get(8)?);
            let (prev_until, may_offer, offers): (Ms, bool, u32) = (r.get(9)?, r.get(10)?, r.get(11)?);
            let state = if ended {
                Standing::Ended
            } else if now >= expires_at || now >= last_seen_at.plus(IDLE) {
                Standing::Expired
            } else if is_next {
                Standing::Confirms
            } else if is_current && now >= rotated_at.plus(DAY) && may_offer {
                let is_copied = offers >= UNTAKEN && now >= rotated_at.plus(2 * DAY);
                if is_copied { Standing::Reused } else { Standing::WantsNew }
            } else if is_current || now <= prev_until {
                Standing::Live
            } else {
                Standing::Reused
            };
            Ok(Found { id: r.get(0)?, user: r.get(1)?, auth_at: r.get(2)?, last_seen_at, state })
        };
        Ok(statement.query_row((hash, now.minus(OFFER)), read).optional()?)
    })
}

/// Whether a session still runs, and its account is not on hold.
pub(crate) fn runs(c: &Conn, id: &SessionId) -> Result<bool, StoreError> {
    let sql = "SELECT EXISTS (SELECT 1 FROM sessions s JOIN users u ON u.id = s.user_id
               WHERE s.id = ?1 AND s.ended_at IS NULL AND s.expires_at > ?2 AND u.state = 'active')";
    Ok(c.prepare_cached(sql)?.query_row((&id.0, c.now()), |r| r.get(0))?)
}

/// For steps that matter: the session may have ended since the request came in.
pub(crate) fn must_run(tx: &Tx, id: &SessionId) -> Result<(), StoreError> {
    if runs(tx, id)? { Ok(()) } else { Err(StoreError::NotFound("the session")) }
}

/// Starts a session. The oldest ones beyond [`MOST`] end.
pub(crate) fn start(
    tx: &Tx,
    user: UserId,
    method: SignInMethod,
    net: &Network,
) -> Result<(SessionId, SessionSecret), StoreError> {
    let (id, secret) = (random_base62(22), new_secret());
    tx.prepare_cached(
        "INSERT INTO sessions (id, user_id, cur_hash, created_at, rotated_at, last_seen_at, expires_at, auth_at, method,
                               ip, country, user_agent)
         VALUES (?1, ?2, ?3, ?4, ?4, ?4, ?5, ?4, ?6, ?7, ?8, ?9)",
    )?
    .execute((
        &id,
        user,
        hash(tx, &secret),
        tx.now(),
        tx.now().plus(ABSOLUTE),
        method,
        net.ip.to_string(),
        net.country,
        &net.user_agent,
    ))?;
    let extra: Vec<String> = tx
        .prepare_cached(
            "SELECT id FROM sessions WHERE user_id = ?1 AND ended_at IS NULL AND id <> ?2
             ORDER BY last_seen_at DESC, created_at DESC LIMIT -1 OFFSET ?3",
        )?
        .query_map((user, &id, MOST - 1), |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    for old in extra {
        end(tx, &old, EndReason::Replaced)?;
    }
    Ok((SessionId(id), secret))
}

/// The browser has shown the new secret: from now on it is the right one.
pub(crate) fn confirm(tx: &Tx, id: &str) -> Result<(), StoreError> {
    tx.prepare_cached(
        "UPDATE sessions SET prev_hash = cur_hash, cur_hash = next_hash, next_hash = NULL, next_at = NULL, offers = 0,
                prev_until = ?2, rotated_at = ?3, last_seen_at = max(last_seen_at, ?3)
         WHERE id = ?1 AND ended_at IS NULL AND next_hash IS NOT NULL",
    )?
    .execute((id, tx.now().plus(GRACE), tx.now()))?;
    Ok(())
}

/// Offers a new secret. `None`: somebody else has just been offered one, whose answer is on its way.
pub(crate) fn offer(tx: &Tx, id: &str) -> Result<Option<SessionSecret>, StoreError> {
    let secret = new_secret();
    let changed = tx
        .prepare_cached(
            "UPDATE sessions SET next_hash = ?2, next_at = ?3, offers = offers + 1
             WHERE id = ?1 AND ended_at IS NULL AND (next_hash IS NULL OR next_at < ?4)",
        )?
        .execute((id, hash(tx, &secret), tx.now(), tx.now().minus(OFFER)))?;
    Ok((changed == 1).then_some(secret))
}

/// A new secret at once, and all older ones die: after "Confirm it's you" and after a change of password or second factor.
pub(crate) fn replace(tx: &Tx, id: &SessionId) -> Result<SessionSecret, StoreError> {
    let secret = new_secret();
    let changed = tx
        .prepare_cached(
            "UPDATE sessions SET cur_hash = ?2, next_hash = NULL, next_at = NULL, offers = 0, prev_hash = NULL,
                    prev_until = NULL, rotated_at = ?3, auth_at = ?3, last_seen_at = ?3
             WHERE id = ?1 AND ended_at IS NULL",
        )?
        .execute((&id.0, hash(tx, &secret), tx.now()))?;
    if changed == 1 { Ok(secret) } else { Err(StoreError::NotFound("the session")) }
}

/// Ends a session, and the live streams that belong to it.
pub(crate) fn end(tx: &Tx, id: &str, why: EndReason) -> Result<bool, StoreError> {
    let changed = tx
        .prepare_cached("UPDATE sessions SET ended_at = ?2, end_reason = ?3 WHERE id = ?1 AND ended_at IS NULL")?
        .execute((id, tx.now(), why.as_str()))?;
    if changed == 1 {
        signals::send(tx, &signals::Stop::Session(id.to_owned()))?;
    }
    Ok(changed == 1)
}

/// Ends every session of a customer except one, and every sign-in that waits for its code: it began with a password or a
/// second factor that may be gone now. Returns how many sessions ended.
pub(crate) fn end_all(tx: &Tx, user: UserId, except: Option<&SessionId>, why: EndReason) -> Result<u32, StoreError> {
    tx.prepare_cached("DELETE FROM sign_in_challenges WHERE subject = 'user' AND subject_id = ?1")?.execute([user])?;
    let ids: Vec<String> = tx
        .prepare_cached("SELECT id FROM sessions WHERE user_id = ?1 AND ended_at IS NULL")?
        .query_map([user], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    let mut ended = 0;
    for id in ids.iter().filter(|id| except.is_none_or(|except| except.0 != **id)) {
        ended += u32::from(end(tx, id, why)?);
    }
    Ok(ended)
}

/// After a restore: signs everybody out, and ends links for passwords and sign-ins that wait for a code. Returns how many
/// sessions ended. No server runs that would have to hear of it.
pub(crate) fn end_for_everybody(tx: &Tx, why: &str) -> Result<usize, StoreError> {
    tx.execute("DELETE FROM sign_in_challenges", ())?;
    tx.execute("UPDATE password_resets SET used_at = ?1 WHERE used_at IS NULL", [tx.now()])?;
    let sql = "UPDATE sessions SET ended_at = ?1, end_reason = ?2 WHERE ended_at IS NULL";
    Ok(tx.execute(sql, (tx.now(), why))?)
}

/// Writes down when sessions were last used.
pub(crate) fn seen(tx: &Tx, seen: &[(String, Ms)]) -> Result<(), StoreError> {
    let mut statement = tx.prepare_cached(
        "UPDATE sessions SET last_seen_at = ?2 WHERE id = ?1 AND ended_at IS NULL AND last_seen_at < ?2",
    )?;
    for (id, at) in seen {
        statement.execute((id, at))?;
    }
    Ok(())
}
