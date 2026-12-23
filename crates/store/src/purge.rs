//! Deletes what is no longer needed (80-server.md 2, 35-security.md 9). The active server runs it once an hour.
//!
//! Most of these tables have no index for their age, so old rows are looked for on a read connection, and the writer only
//! deletes what was found: at most 500 rows in one transaction, so a purge never makes a request wait. Ledger, hourly
//! totals and the audit log stay: nothing here touches them, and the database would refuse it.

use std::time::Duration;

use blance_common::{Ms, RequestId};
use rusqlite::params_from_iter;
use rusqlite::types::Value as Cell;
use serde_json::Value;

use crate::rows::stored;
use crate::store::Store;
use crate::{Conn, StoreError, Tx, ledger, settings};

/// Rows that go in one transaction.
const PORTION: usize = 500;
/// Rows that are looked for at once. Each search may read a whole table.
const FOUND: usize = 20_000;
const DAY: Duration = Duration::from_secs(24 * 60 * 60);
const REQUEST_DAYS: u32 = 400;
const ADDRESS_DAYS: u32 = 90;

/// One kind of old row.
struct Old {
    name: &'static str,
    table: &'static str,
    days: u32,
    /// The columns that name a row.
    key: &'static [&'static str],
    /// `?1` is the moment before which it is old.
    is_old: &'static str,
    /// What happens to it instead of being deleted.
    set: Option<&'static str>,
}

const fn old(table: &'static str, days: u32, key: &'static [&'static str], is_old: &'static str) -> Old {
    Old { name: table, table, days, key, is_old, set: None }
}

/// The end of a device is the earliest of its three ends (35-security.md 9). Nobody writes down that one has expired.
macro_rules! device_is_old {
    () => {
        "min(coalesce(ended_at, expires_at), expires_at, last_seen_at + 7776000000) < ?1"
    };
}

const OLD: &[Old] = &[
    old("signups", 7, &["id"], "expires_at < ?1"),
    old("email_proofs", 7, &["id"], "expires_at < ?1"),
    old("password_resets", 7, &["secret_hash"], "expires_at < ?1"),
    old("sign_in_challenges", 7, &["secret_hash"], "expires_at < ?1"),
    // The longest window of a bucket is one day.
    old("throttles", 2, &["bucket"], "window_at < ?1 AND coalesce(blocked_until, 0) < ?1"),
    old("device_requests", 90, &["id"], "expires_at < ?1"),
    old("sessions", 90, &["id"], "(ended_at < ?1 OR expires_at < ?1)"),
    old("operator_sessions", 90, &["id"], "(ended_at < ?1 OR expires_at < ?1)"),
    old("security_events", 90, &["id"], "at < ?1"),
    old(
        "telegram_links",
        90,
        &["id"],
        "((state = 'ended' AND ended_at < ?1) OR (state IN ('offered', 'claimed') AND created_at < ?1))",
    ),
    // A key keeps the row number of the device that made it, so such a device stays, without its addresses and its name.
    old(
        "devices",
        90,
        &["id"],
        concat!(
            device_is_old!(),
            " AND NOT EXISTS (SELECT 1 FROM api_keys WHERE device_id = devices.id)
              AND NOT EXISTS (SELECT 1 FROM device_requests WHERE device_id = devices.id)"
        ),
    ),
    Old {
        name: "device_addresses",
        table: "devices",
        days: 90,
        key: &["id"],
        is_old: concat!(device_is_old!(), " AND (created_ip IS NOT NULL OR last_ip IS NOT NULL OR name <> 'erased')"),
        set: Some("created_ip = NULL, last_ip = NULL, name = 'erased'"),
    },
    old("refusals", 90, &["user_id", "hour", "key_id", "code", "model"], "hour < ?1"),
    old("order_payloads", 400, &["id"], "at < ?1"),
    old("outbox", 30, &["id"], "created_at < ?1"),
    old("once", 1, &["scope", "actor", "token"], "at < ?1"),
    old("signals", 1, &["id"], "at < ?1"),
    old("minutes", 30, &["at", "name"], "at < ?1"),
    old("barred", 0, &["value_hash"], "delete_after < ?1"),
];

impl Old {
    /// The names of old rows.
    fn find(&self, c: &Conn) -> Result<Vec<Vec<Cell>>, StoreError> {
        let (key, table, is_old) = (self.key.join(", "), self.table, self.is_old);
        let sql = format!("SELECT {key} FROM {table} WHERE {is_old} LIMIT ?2");
        let mut statement = c.prepare_cached(&sql)?;
        let rows = statement
            .query_map((ago(c, self.days), stored(FOUND)), |r| (0..self.key.len()).map(|n| r.get(n)).collect())?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Deletes these rows, except those that have become young again since they were found.
    fn remove(&self, tx: &Tx, rows: Vec<Vec<Cell>>) -> Result<u64, StoreError> {
        let names: Vec<String> = self.key.iter().enumerate().map(|(n, name)| format!("{name} = ?{}", n + 2)).collect();
        let change = match self.set {
            Some(set) => format!("UPDATE {} SET {set}", self.table),
            None => format!("DELETE FROM {}", self.table),
        };
        let mut statement =
            tx.prepare_cached(&format!("{change} WHERE {} AND {}", names.join(" AND "), self.is_old))?;
        let mut gone = 0;
        for row in rows {
            let before = Cell::Integer(ago(tx, self.days).get());
            gone += count(statement.execute(params_from_iter(std::iter::once(before).chain(row)))?);
        }
        Ok(gone)
    }

    async fn purge(&'static self, store: &Store) -> Result<u64, StoreError> {
        let mut gone = 0;
        loop {
            let mut rows = store.read(|c| self.find(c)).await?;
            let is_all = rows.len() < FOUND;
            let mut went = 0;
            while !rows.is_empty() {
                let portion = rows.split_off(rows.len().saturating_sub(PORTION));
                went += store.write(move |tx| self.remove(tx, portion)).await?;
            }
            gone += went;
            // Nothing went although there was something: do not look for the same rows for ever.
            if is_all || went == 0 {
                return Ok(gone);
            }
        }
    }
}

/// How far the addresses of requests are already removed, so that each run looks only at one more hour.
const ADDRESSES_UNTIL: &str = "purge.request_addresses_until";

/// How many rows went, by kind. Kinds without old rows are left out.
pub type Purged = Vec<(&'static str, u64)>;

/// Deletes everything that is old enough now.
pub async fn run(store: &Store) -> Result<Purged, StoreError> {
    let mut purged = Purged::new();
    for old in OLD {
        note(&mut purged, old.name, old.purge(store).await?);
    }
    note(&mut purged, "request_addresses", addresses(store).await?);
    note(&mut purged, "requests", requests(store).await?);
    note(&mut purged, "strict_bound", store.write(ledger::relax_strict).await?);
    Ok(purged)
}

fn note(purged: &mut Purged, name: &'static str, rows: u64) {
    if rows > 0 {
        purged.push((name, rows));
    }
}

fn ago(c: &Conn, days: u32) -> Ms {
    c.now().minus(DAY * days)
}

fn count(rows: usize) -> u64 {
    u64::try_from(rows).unwrap_or(u64::MAX)
}

/// Removes address and country of requests after 90 days.
///
/// Each portion begins where the one before has ended, so a long backlog costs no more for each row than a short one.
async fn addresses(store: &Store) -> Result<u64, StoreError> {
    let (mut gone, mut after) = (0, None);
    loop {
        let (went, last) = store.write(move |tx| remove_addresses(tx, after)).await?;
        gone += went;
        if last.is_none() {
            return Ok(gone);
        }
        after = last;
    }
}

/// One portion after the request `after`, by its time and number. Returns how many addresses went and the last request
/// that was looked at; `None`: there are no more.
fn remove_addresses(tx: &Tx, after: Option<(Ms, RequestId)>) -> Result<(u64, Option<(Ms, RequestId)>), StoreError> {
    let until = ago(tx, ADDRESS_DAYS);
    let (time, id) = match after {
        Some(after) => after,
        None => {
            let mark = settings::recall(tx, ADDRESSES_UNTIL)?.and_then(|value| value.as_i64()).unwrap_or(0);
            // A mark in the future was made while the clock was wrong. Then everything is looked at once more.
            (Ms::new(if mark > until.get() { 0 } else { mark }), RequestId(0))
        }
    };
    let sql = "SELECT started_at, id FROM requests WHERE started_at >= ?1 AND started_at < ?2 AND (started_at > ?1 OR id > ?3)
               ORDER BY started_at, id LIMIT ?4";
    let rows: Vec<(Ms, RequestId)> = tx
        .prepare_cached(sql)?
        .query_map((time, until, id, stored(PORTION)), |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<_, _>>()?;
    let mut gone = 0;
    {
        let sql = "UPDATE requests SET ip = NULL, country = NULL
                   WHERE id = ?1 AND (ip IS NOT NULL OR country IS NOT NULL)";
        let mut statement = tx.prepare_cached(sql)?;
        for (_, id) in &rows {
            gone += count(statement.execute([id])?);
        }
    }
    let last = rows.last().copied().filter(|_| rows.len() == PORTION);
    if last.is_none() && until.get() > 0 {
        settings::remember(tx, ADDRESSES_UNTIL, &Value::from(until.get()))
            .map_err(|e| StoreError::Unreadable(e.to_string()))?;
    }
    Ok((gone, last))
}

/// Deletes requests after 400 days. First it is written down from when on the details are complete, always a full hour:
/// whoever compares details with hourly totals must not start in the middle of what is being deleted.
async fn requests(store: &Store) -> Result<u64, StoreError> {
    let from = store
        .write(|tx| {
            let from = ago(tx, REQUEST_DAYS).get();
            settings::set_requests_from(tx, Ms::new((from - from.rem_euclid(3_600_000)).max(0)))
        })
        .await?;
    let mut gone = 0;
    while let n @ 1.. = store.write(move |tx| delete_requests(tx, from)).await? {
        gone += n;
    }
    Ok(gone)
}

fn delete_requests(tx: &Tx, before: Ms) -> Result<u64, StoreError> {
    let sql = "DELETE FROM requests WHERE id IN
               (SELECT id FROM requests WHERE started_at < ?1 AND state <> 'running' ORDER BY started_at LIMIT ?2)";
    Ok(count(tx.prepare_cached(sql)?.execute((before, stored(PORTION)))?))
}
