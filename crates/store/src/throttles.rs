//! Counters of wrong attempts that survive a restart: the table `throttles`. Which buckets there are and how strict they
//! are is decided by `accounts`.

use std::time::Duration;

use blance_common::Ms;
use rusqlite::OptionalExtension as _;

use crate::{Conn, StoreError, Tx};

/// How many failures in which time, and what follows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rule {
    pub most: u32,
    pub window: Duration,
    pub block: Duration,
}

/// The state of one bucket.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Throttle {
    /// Failures in the current window.
    pub fails: u32,
    pub window_at: Ms,
    pub blocked_until: Option<Ms>,
}

impl Throttle {
    /// How long to wait still. `None`: not blocked.
    pub fn wait(&self, now: Ms) -> Option<Duration> {
        self.blocked_until.filter(|until| *until > now).map(|until| until.since(now))
    }
}

pub fn get(c: &Conn, bucket: &str) -> Result<Option<Throttle>, StoreError> {
    let sql = "SELECT fails, window_at, blocked_until FROM throttles WHERE bucket = ?1";
    let read =
        |r: &rusqlite::Row<'_>| Ok(Throttle { fails: r.get(0)?, window_at: r.get(1)?, blocked_until: r.get(2)? });
    Ok(c.prepare_cached(sql)?.query_row([bucket], read).optional()?)
}

/// Counts one failure. A new window begins when the old one is over; the failure number `most` blocks the bucket.
pub fn fail(tx: &Tx, bucket: &str, rule: Rule) -> Result<Throttle, StoreError> {
    let now = tx.now();
    let mut throttle = match get(tx, bucket)? {
        // A clock that was set back does not make the window longer than it is.
        Some(old) if old.window_at <= now && now.since(old.window_at) < rule.window => old,
        old => Throttle { fails: 0, window_at: now, blocked_until: old.and_then(|t| t.blocked_until) },
    };
    throttle.fails = throttle.fails.saturating_add(1);
    if throttle.fails >= rule.most {
        let until = now.plus(rule.block);
        throttle.blocked_until = Some(throttle.blocked_until.map_or(until, |old| old.max(until)));
    }
    save(tx, bucket, &throttle)?;
    Ok(throttle)
}

/// Writes a state that was counted in memory.
pub fn save(tx: &Tx, bucket: &str, throttle: &Throttle) -> Result<(), StoreError> {
    tx.prepare_cached(
        "INSERT INTO throttles (bucket, fails, window_at, blocked_until) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT (bucket) DO UPDATE SET fails = excluded.fails, window_at = excluded.window_at,
         blocked_until = excluded.blocked_until",
    )?
    .execute((bucket, throttle.fails, throttle.window_at, throttle.blocked_until))?;
    Ok(())
}

/// Forgets every bucket that begins with `prefix`: after the right password or a reset.
pub fn clear(tx: &Tx, prefix: &str) -> Result<(), StoreError> {
    tx.prepare_cached("DELETE FROM throttles WHERE bucket >= ?1 AND bucket < ?1 || char(0x10ffff)")?
        .execute([prefix])?;
    Ok(())
}
