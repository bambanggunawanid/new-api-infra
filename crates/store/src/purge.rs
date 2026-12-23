//! Deletes what is no longer needed (80-server.md 2, 35-security.md 9). The active server runs it once an hour.
//!
//! At most 500 rows go in one transaction, so a purge never makes a request wait. Ledger, hourly totals and the audit log
//! stay: nothing here touches them, and the database would refuse it.

use std::time::Duration;

use blance_common::Ms;
use serde_json::Value;

use crate::store::Store;
use crate::{StoreError, Tx, ledger, settings};

const PORTION: u32 = 500;
const DAY: Duration = Duration::from_secs(24 * 60 * 60);
const REQUEST_DAYS: u32 = 400;
const ADDRESS_DAYS: u32 = 90;

/// One kind of old row: `?1` is the moment before which it is old, `?2` the size of a portion.
struct Old {
    name: &'static str,
    days: u32,
    sql: &'static str,
}

const OLD: &[Old] = &[
    Old { name: "signups", days: 7, sql: "DELETE FROM signups WHERE rowid IN (SELECT rowid FROM signups WHERE expires_at < ?1 LIMIT ?2)" },
    Old {
        name: "email_proofs",
        days: 7,
        sql: "DELETE FROM email_proofs WHERE rowid IN (SELECT rowid FROM email_proofs WHERE expires_at < ?1 LIMIT ?2)",
    },
    Old {
        name: "password_resets",
        days: 7,
        sql: "DELETE FROM password_resets WHERE secret_hash IN
              (SELECT secret_hash FROM password_resets WHERE expires_at < ?1 LIMIT ?2)",
    },
    Old {
        name: "sign_in_challenges",
        days: 7,
        sql: "DELETE FROM sign_in_challenges WHERE secret_hash IN
              (SELECT secret_hash FROM sign_in_challenges WHERE expires_at < ?1 LIMIT ?2)",
    },
    // The longest window of a bucket is one day.
    Old {
        name: "throttles",
        days: 2,
        sql: "DELETE FROM throttles WHERE bucket IN
              (SELECT bucket FROM throttles WHERE window_at < ?1 AND coalesce(blocked_until, 0) < ?1 LIMIT ?2)",
    },
    Old {
        name: "device_requests",
        days: 90,
        sql: "DELETE FROM device_requests WHERE rowid IN
              (SELECT rowid FROM device_requests WHERE expires_at < ?1 LIMIT ?2)",
    },
    Old {
        name: "sessions",
        days: 90,
        sql: "DELETE FROM sessions WHERE rowid IN
              (SELECT rowid FROM sessions WHERE ended_at < ?1 OR expires_at < ?1 LIMIT ?2)",
    },
    Old {
        name: "operator_sessions",
        days: 90,
        sql: "DELETE FROM operator_sessions WHERE rowid IN
              (SELECT rowid FROM operator_sessions WHERE ended_at < ?1 OR expires_at < ?1 LIMIT ?2)",
    },
    Old {
        name: "security_events",
        days: 90,
        sql: "DELETE FROM security_events WHERE id IN (SELECT id FROM security_events WHERE at < ?1 LIMIT ?2)",
    },
    Old {
        name: "telegram_links",
        days: 90,
        sql: "DELETE FROM telegram_links WHERE id IN (SELECT id FROM telegram_links
              WHERE (state = 'ended' AND ended_at < ?1) OR (state IN ('offered', 'claimed') AND created_at < ?1) LIMIT ?2)",
    },
    // A key keeps the row number of the device that made it, so such a device stays, without its addresses.
    Old {
        name: "devices",
        days: 90,
        sql: "DELETE FROM devices WHERE id IN (SELECT id FROM devices d WHERE ended_at < ?1
              AND NOT EXISTS (SELECT 1 FROM api_keys WHERE device_id = d.id)
              AND NOT EXISTS (SELECT 1 FROM device_requests WHERE device_id = d.id) LIMIT ?2)",
    },
    Old {
        name: "device_addresses",
        days: 90,
        sql: "UPDATE devices SET created_ip = NULL, last_ip = NULL WHERE id IN (SELECT id FROM devices
              WHERE ended_at < ?1 AND (created_ip IS NOT NULL OR last_ip IS NOT NULL) LIMIT ?2)",
    },
    Old {
        name: "refusals",
        days: 90,
        sql: "DELETE FROM refusals WHERE (user_id, hour, key_id, code, model) IN
              (SELECT user_id, hour, key_id, code, model FROM refusals WHERE hour < ?1 LIMIT ?2)",
    },
    Old {
        name: "order_payloads",
        days: 400,
        sql: "DELETE FROM order_payloads WHERE id IN (SELECT id FROM order_payloads WHERE at < ?1 LIMIT ?2)",
    },
    Old {
        name: "outbox",
        days: 30,
        sql: "DELETE FROM outbox WHERE id IN (SELECT id FROM outbox WHERE created_at < ?1 LIMIT ?2)",
    },
    Old {
        name: "once",
        days: 1,
        sql: "DELETE FROM once WHERE (scope, actor, token) IN
              (SELECT scope, actor, token FROM once WHERE at < ?1 LIMIT ?2)",
    },
    Old {
        name: "signals",
        days: 1,
        sql: "DELETE FROM signals WHERE id IN (SELECT id FROM signals WHERE at < ?1 LIMIT ?2)",
    },
    Old {
        name: "minutes",
        days: 30,
        sql: "DELETE FROM minutes WHERE (at, name) IN (SELECT at, name FROM minutes WHERE at < ?1 LIMIT ?2)",
    },
    Old {
        name: "barred",
        days: 0,
        sql: "DELETE FROM barred WHERE value_hash IN (SELECT value_hash FROM barred WHERE delete_after < ?1 LIMIT ?2)",
    },
];

/// How far the addresses of requests are already removed, so that each run looks only at one more hour.
const ADDRESSES_UNTIL: &str = "purge.request_addresses_until";

/// How many rows went, by kind. Kinds without old rows are left out.
pub type Purged = Vec<(&'static str, u64)>;

/// Deletes everything that is old enough now.
pub async fn run(store: &Store) -> Result<Purged, StoreError> {
    let mut purged = Purged::new();
    for old in OLD {
        let mut gone = 0;
        while let n @ 1.. = store.write(move |tx| delete(tx, old.sql, ago(tx, old.days))).await? {
            gone += n;
        }
        note(&mut purged, old.name, gone);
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

fn ago(tx: &Tx, days: u32) -> Ms {
    tx.now().minus(DAY * days)
}

fn delete(tx: &Tx, sql: &str, before: Ms) -> Result<u64, StoreError> {
    let gone = tx.prepare_cached(sql)?.execute((before, PORTION))?;
    Ok(u64::try_from(gone).unwrap_or(u64::MAX))
}

/// Removes address and country of requests after 90 days.
async fn addresses(store: &Store) -> Result<u64, StoreError> {
    let mut gone = 0;
    loop {
        let n = store
            .write(|tx| {
                let from = settings::recall(tx, ADDRESSES_UNTIL)?.and_then(|v| v.as_i64()).unwrap_or(0);
                let until = ago(tx, ADDRESS_DAYS);
                let n = tx
                    .prepare_cached(
                        "UPDATE requests SET ip = NULL, country = NULL WHERE id IN (SELECT id FROM requests
                         WHERE started_at >= ?1 AND started_at < ?2 AND (ip IS NOT NULL OR country IS NOT NULL)
                         ORDER BY started_at LIMIT ?3)",
                    )?
                    .execute((from, until, PORTION))?;
                if n == 0 && until.get() > from {
                    settings::remember(tx, ADDRESSES_UNTIL, &Value::from(until.get()))
                        .map_err(|e| StoreError::Unreadable(e.to_string()))?;
                }
                Ok::<_, StoreError>(u64::try_from(n).unwrap_or(u64::MAX))
            })
            .await?;
        if n == 0 {
            return Ok(gone);
        }
        gone += n;
    }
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
    delete(
        tx,
        "DELETE FROM requests WHERE id IN
         (SELECT id FROM requests WHERE started_at < ?1 AND state <> 'running' ORDER BY started_at LIMIT ?2)",
        before,
    )
}
