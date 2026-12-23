use std::time::Duration;

use blance_common::{Dev, Id, Key, KeyId, Secret, Tok, UserId};
use blance_store::names::StateBy;
use blance_store::signals::{self, Stop};
use blance_store::{Conn, StoreError, Tx};
use blance_vault::Domain;
use rusqlite::Params;
use serde_json::json;

use super::{Holder, IDLE, SEEN};
use crate::house::KeyError;
use crate::house::events::{event, kind, tell_key};
use crate::house::keys::{close, pause, show};
use crate::{Accounts, TokenKind, Visit, token_kind};

/// `end_reason` of a device whose time is over. Nobody asked for that, so the customer hears of the keys that stop.
const EXPIRED: &str = "expired";
/// Before a device or a token ends by time, the customer is told this long …
const WARNING: Duration = Duration::from_secs(7 * 24 * 60 * 60);
/// … unless it was made for a shorter time than this: then they know.
const SHORT: Duration = Duration::from_secs(14 * 24 * 60 * 60);
/// As many end in one transaction.
const PORTION: u32 = 100;

impl Accounts {
    /// Signs a program out. Its own key is deleted; other keys it made are paused, and the customer can resume those.
    pub async fn remove_device(&self, visit: &Visit, id: Id<Dev>) -> Result<(), KeyError> {
        self.remove(visit, TokenKind::Device, id.to_string()).await
    }

    /// Ends a personal token and pauses the keys it made.
    pub async fn remove_token(&self, visit: &Visit, id: Id<Tok>) -> Result<(), KeyError> {
        self.remove(visit, TokenKind::Personal, id.to_string()).await
    }

    async fn remove(&self, visit: &Visit, of: TokenKind, id: String) -> Result<(), KeyError> {
        let visit = visit.clone();
        self.store()
            .write(move |tx| {
                let found = holders(tx, of, "public_id = ?1 AND user_id = ?2", (id, visit.customer.user))?;
                let (user, holder) = found.first().ok_or(KeyError::NotFound)?;
                Ok(end(tx, *user, holder, "removed", Some(&visit.network))?)
            })
            .await
    }

    /// `POST /oauth/revoke`: signing out on the device. It says nothing about tokens it does not know.
    pub async fn revoke_token(&self, token: Secret<String>) -> Result<(), StoreError> {
        let of = match token_kind(token.expose()) {
            Some(of @ (TokenKind::Device | TokenKind::Personal)) => of,
            _ => return Ok(()),
        };
        self.store()
            .write(move |tx| {
                for hash in tx.vault().macs(Domain::Token, token.expose().as_bytes()) {
                    for (user, holder) in holders(tx, of, "token_hash = ?1", [hash])? {
                        end(tx, user, &holder, "signed_out", None)?;
                    }
                }
                Ok(())
            })
            .await
    }

    /// The job: warns a week before a device or a token ends, and ends what is over, with its keys. Otherwise a key would go
    /// on for ever whose maker nobody can see any more.
    pub(crate) async fn end_programs_in_time(&self) -> Result<(), StoreError> {
        let is_quiet = |c: &Conn| Ok::<_, StoreError>(ending_soon(c)?.is_empty() && over(c)?.is_empty());
        while !self.store().read(is_quiet).await? {
            self.store()
                .write(|tx| {
                    for (user, holder) in ending_soon(tx)? {
                        warn(tx, user, &holder)?;
                    }
                    for (user, holder) in over(tx)? {
                        end(tx, user, &holder, EXPIRED, None)?;
                    }
                    Ok::<_, StoreError>(())
                })
                .await?;
        }
        Ok(())
    }
}

/// Devices or tokens that have not ended and that `filter` finds, with their customers.
pub(super) fn holders(
    c: &Conn,
    of: TokenKind,
    filter: &str,
    values: impl Params,
) -> Result<Vec<(UserId, Holder)>, StoreError> {
    let is_device = of == TokenKind::Device;
    let table = if is_device { "devices" } else { "personal_tokens" };
    let sql = format!(
        "SELECT user_id, id, name, public_id FROM {table} WHERE ended_at IS NULL AND {filter} ORDER BY id LIMIT {PORTION}"
    );
    let mut statement = c.prepare_cached(&sql)?;
    let rows = statement.query_map(values, |r| {
        let (row, name) = (r.get(1)?, r.get(2)?);
        let holder = if is_device {
            Holder::Device { row, id: r.get(3)?, name }
        } else {
            Holder::Token { row, id: r.get(3)?, name }
        };
        Ok((r.get(0)?, holder))
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

fn over(c: &Conn) -> Result<Vec<(UserId, Holder)>, StoreError> {
    let idle = format!("(expires_at <= ?1 OR {SEEN} <= ?2)");
    let mut all = holders(c, TokenKind::Device, &idle, (c.now(), c.now().minus(IDLE)))?;
    all.extend(holders(c, TokenKind::Personal, "expires_at <= ?1", [c.now()])?);
    Ok(all)
}

fn ending_soon(c: &Conn) -> Result<Vec<(UserId, Holder)>, StoreError> {
    let mut all = Vec::new();
    for (of, table, column) in
        [(TokenKind::Device, "devices", "device_id"), (TokenKind::Personal, "personal_tokens", "token_id")]
    {
        let filter = format!(
            "expires_at > ?1 AND expires_at <= ?2 AND expires_at - created_at >= ?3
             AND EXISTS (SELECT 1 FROM api_keys k WHERE k.{column} = {table}.id AND k.state = 'active')
             AND NOT EXISTS (SELECT 1 FROM security_events e WHERE e.user_id = {table}.user_id AND e.kind = ?4
                             AND e.detail ->> 'id' = {table}.public_id)"
        );
        let short = i64::try_from(SHORT.as_millis()).unwrap_or(i64::MAX);
        let values = (c.now(), c.now().plus(WARNING), short, kind::PROGRAM_ENDS_SOON);
        all.extend(holders(c, of, &filter, values)?);
    }
    Ok(all)
}

fn warn(tx: &Tx, user: UserId, holder: &Holder) -> Result<(), StoreError> {
    event(tx, user, kind::PROGRAM_ENDS_SOON, None, &json!({"id": holder.id(), "name": holder.name()}))?;
    for key in keys_of(tx, user, holder)?.iter().filter(|key| key.is_active) {
        let (named, by) = ((key.id, key.name.as_str()), Some(holder.name()));
        tell_key(tx, user, kind::KEY_ENDS_SOON, None, named, "stops within 7 days", by)?;
    }
    Ok(())
}

struct Made {
    row: KeyId,
    id: Id<Key>,
    name: String,
    /// The key that a device spends with.
    is_own: bool,
    is_active: bool,
}

/// The keys that a device or a token has made and that are not deleted.
fn keys_of(c: &Conn, user: UserId, holder: &Holder) -> Result<Vec<Made>, StoreError> {
    let (device, token) = holder.rows();
    let sql = "SELECT id, public_id, name, kind = 'device', state = 'active' FROM api_keys
               WHERE user_id = ?1 AND (device_id = ?2 OR token_id = ?3) AND state <> 'deleted'";
    let mut statement = c.prepare_cached(sql)?;
    let rows = statement.query_map((user, device, token), |r| {
        Ok(Made { row: r.get(0)?, id: r.get(1)?, name: r.get(2)?, is_own: r.get(3)?, is_active: r.get(4)? })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Ends a device or a token, its live streams, and what it can spend.
///
/// The device's own key is deleted: its secret lies on a machine that is signed out. Keys that a program made for something
/// else are only paused, because the customer may still need them.
pub(super) fn end(
    tx: &Tx,
    user: UserId,
    holder: &Holder,
    why: &str,
    from: Option<&blance_common::Network>,
) -> Result<(), StoreError> {
    let what = match holder {
        Holder::Device { row, id, .. } => {
            let sql = "UPDATE devices SET ended_at = ?2, end_reason = ?3 WHERE id = ?1 AND ended_at IS NULL";
            tx.prepare_cached(sql)?.execute((row, tx.now(), why))?;
            signals::send(tx, &Stop::Device(*id))?;
            kind::DEVICE_REMOVED
        }
        Holder::Token { row, id, .. } => {
            let sql = "UPDATE personal_tokens SET ended_at = ?2 WHERE id = ?1 AND ended_at IS NULL";
            tx.prepare_cached(sql)?.execute((row, tx.now()))?;
            // Live streams of a personal token are found under the kind for sessions, by the token's public id.
            signals::send(tx, &Stop::Session(id.to_string()))?;
            kind::TOKEN_REMOVED
        }
    };
    for key in keys_of(tx, user, holder)? {
        if key.is_own {
            close(tx, key.row, key.id, StateBy::System, Some("its device was signed out"))?;
        } else if pause(tx, key.row, key.id, StateBy::System, Some("the program that made it was signed out"))? {
            signals::send(tx, &Stop::Key(key.id))?;
            show(tx, user, key.row)?;
        }
        if why == EXPIRED && key.is_active {
            let what = if key.is_own { kind::KEY_DELETED } else { kind::KEY_PAUSED };
            tell_key(tx, user, what, None, (key.id, &key.name), "stopped", Some(holder.name()))?;
        }
    }
    event(tx, user, what, from, &json!({"id": holder.id(), "name": holder.name(), "why": why}))
}

/// Takes back every Allow whose program has not fetched its token yet.
pub(crate) fn withdraw(tx: &Tx, user: UserId) -> Result<(), StoreError> {
    let sql = "UPDATE device_requests SET state = 'denied' WHERE user_id = ?1 AND state = 'approved'";
    tx.prepare_cached(sql)?.execute([user])?;
    Ok(())
}

/// Ends everything a customer has let in, because the account is in doubt: devices, personal tokens, and programs that were
/// allowed but have not come yet. Returns how many devices and tokens ended.
#[expect(dead_code, reason = "the half for customers calls it, for example after a password reset")]
pub(crate) fn end_all(tx: &Tx, user: UserId, why: &str) -> Result<usize, StoreError> {
    withdraw(tx, user)?;
    let mut count = 0;
    for of in [TokenKind::Device, TokenKind::Personal] {
        loop {
            let found = holders(tx, of, "user_id = ?1", [user])?;
            if found.is_empty() {
                break;
            }
            for (user, holder) in &found {
                end(tx, *user, holder, why, None)?;
            }
            count += found.len();
        }
    }
    Ok(count)
}
