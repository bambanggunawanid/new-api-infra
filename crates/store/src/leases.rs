//! Which servers are alive and which one runs the jobs: the table `leases` (10-money.md 3.3, 80-server.md 2).
//!
//! Every server has one row `instance:<id>` that its writer renews. Whether a server is dead is never decided by comparing
//! clocks: it is dead when somebody has looked at the same `until` for 45 s on their own monotonic clock. The one row
//! `active` names the server that runs the jobs.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use blance_common::Ms;
use rusqlite::{Connection, OptionalExtension as _};
use serde::{Deserialize, Serialize};

use crate::{Conn, StoreError, Tx};

/// How often a server renews its row.
pub const RENEW: Duration = Duration::from_secs(5);
/// How far ahead `until` is written.
pub const VALID: Duration = Duration::from_secs(30);
/// A server whose row has not moved for this long is dead.
pub const DEAD_AFTER: Duration = Duration::from_secs(45);

const INSTANCE: &str = "instance:";
const ACTIVE: &str = "active";

/// What a server says about itself in `leases.data`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct About {
    /// `blue` or `green`: which container it runs in. It is not the name of the instance, because the next process in
    /// the same container must not keep the lease of a dead one alive.
    pub slot: String,
    pub version: String,
    pub started_at: Option<Ms>,
}

/// A row `instance:<id>`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lease {
    pub instance: String,
    pub until: Ms,
    pub about: About,
}

/// Writes or renews the row of this server. [`Store::go_live`](crate::Store::go_live) does it the first time and the
/// writer from then on.
pub(crate) fn beat(tx: &Tx, about: &About) -> Result<(), StoreError> {
    let (name, until) = (format!("{INSTANCE}{}", tx.instance()), tx.now().plus(VALID));
    let data = serde_json::to_string(about).unwrap_or_else(|_| "{}".to_owned());
    tx.prepare_cached(
        "INSERT INTO leases (name, holder, until, data) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT (name) DO UPDATE SET until = excluded.until, data = excluded.data",
    )?
    .execute((name, tx.instance(), until, data))?;
    tx.prepare_cached("UPDATE leases SET until = ?1 WHERE name = ?2 AND holder = ?3")?.execute((
        until,
        ACTIVE,
        tx.instance(),
    ))?;
    Ok(())
}

/// Renews the row of this server now. SQLite skips a page that has not changed, so this always changes something: when it
/// commits, the disk has taken a page. `false`: this server has no row.
pub fn renew(tx: &Tx) -> Result<bool, StoreError> {
    let mut renew = tx.prepare_cached("UPDATE leases SET until = max(until + 1, ?1) WHERE name = ?2")?;
    Ok(renew.execute((tx.now().plus(VALID), format!("{INSTANCE}{}", tx.instance())))? == 1)
}

/// Removes the rows of all servers but this one: they wrote them into the original of a copy that came back, and none of them
/// runs on the copy. Without this the first server would wait until they are dead before it does the jobs and gives back
/// what they had reserved.
pub fn forget_others(tx: &Tx) -> Result<usize, StoreError> {
    Ok(tx.prepare_cached("DELETE FROM leases WHERE holder <> ?1")?.execute([tx.instance()])?)
}

/// Removes the row of this server, so nobody has to wait for it to be dead. The last thing a stopping server does.
pub(crate) fn leave(tx: &Tx) -> Result<(), StoreError> {
    give_active(tx)?;
    forget(tx, tx.instance())
}

pub(crate) fn forget(tx: &Tx, instance: &str) -> Result<(), StoreError> {
    tx.prepare_cached("DELETE FROM leases WHERE name = ?1")?.execute([format!("{INSTANCE}{instance}")])?;
    Ok(())
}

/// All servers that have a row, alive or not.
pub fn all(c: &Conn) -> Result<Vec<Lease>, StoreError> {
    read_all(c)
}

pub(crate) fn read_all(c: &Connection) -> Result<Vec<Lease>, StoreError> {
    let mut statement = c.prepare_cached(
        "SELECT holder, until, data FROM leases WHERE name >= 'instance:' AND name < 'instance;' ORDER BY name",
    )?;
    let rows = statement.query_map((), |r| {
        let data: String = r.get(2)?;
        Ok(Lease { instance: r.get(0)?, until: r.get(1)?, about: serde_json::from_str(&data).unwrap_or_default() })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// The instance that runs the jobs. `None`: nobody.
pub fn active(c: &Conn) -> Result<Option<String>, StoreError> {
    read_active(c)
}

pub(crate) fn read_active(c: &Connection) -> Result<Option<String>, StoreError> {
    Ok(c.prepare_cached("SELECT holder FROM leases WHERE name = 'active'")?.query_row((), |r| r.get(0)).optional()?)
}

/// Whether this server runs the jobs. A job that must not run twice asks this inside its own transaction.
pub fn is_active(c: &Conn) -> Result<bool, StoreError> {
    Ok(active(c)?.as_deref() == Some(c.instance()))
}

/// Gives the jobs to a server, whoever has them now: what `take-active` does during a deploy. The server that had them
/// notices within a second.
pub fn make_active(tx: &Tx, instance: &str) -> Result<(), StoreError> {
    tx.prepare_cached(
        "INSERT INTO leases (name, holder, until) VALUES ('active', ?1, ?2)
         ON CONFLICT (name) DO UPDATE SET holder = excluded.holder, until = excluded.until",
    )?
    .execute((instance, tx.now().plus(VALID)))?;
    Ok(())
}

/// Lets the jobs go, if this server has them. Any other live server may take them then.
pub fn give_active(tx: &Tx) -> Result<(), StoreError> {
    tx.prepare_cached("DELETE FROM leases WHERE name = 'active' AND holder = ?1")?.execute([tx.instance()])?;
    Ok(())
}

/// Takes the jobs when nobody has them, or when their holder's row is still the one that was seen dead.
pub(crate) fn take_active(tx: &Tx, dead: &[(String, Ms)]) -> Result<bool, StoreError> {
    let free = match active(tx)? {
        None => true,
        Some(holder) if holder == tx.instance() => return Ok(true),
        Some(holder) => match until(tx, &holder)? {
            // No row at all: its server is gone.
            None => true,
            Some(until) => dead.contains(&(holder, until)),
        },
    };
    if free {
        make_active(tx, tx.instance())?;
    }
    Ok(free)
}

/// `until` of one server's row.
pub(crate) fn until(c: &Connection, instance: &str) -> Result<Option<Ms>, StoreError> {
    Ok(c.prepare_cached("SELECT until FROM leases WHERE name = ?1")?
        .query_row([format!("{INSTANCE}{instance}")], |r| r.get(0))
        .optional()?)
}

/// What this process has seen of the others' rows, and since when.
#[derive(Debug, Default)]
pub(crate) struct Liveness {
    seen: HashMap<String, (Lease, Instant)>,
}

impl Liveness {
    /// Takes in what the table says now.
    pub fn look(&mut self, leases: Vec<Lease>, at: Instant) {
        let mut seen = HashMap::with_capacity(leases.len());
        for lease in leases {
            let since = match self.seen.get(&lease.instance) {
                Some((old, since)) if old.until == lease.until => *since,
                _ => at,
            };
            seen.insert(lease.instance.clone(), (lease, since));
        }
        self.seen = seen;
    }

    fn is_alive(since: Instant, at: Instant) -> bool {
        at.saturating_duration_since(since) < DEAD_AFTER
    }

    /// The servers that have not moved for too long, each with the `until` it was seen with.
    pub fn dead(&self, at: Instant) -> Vec<(String, Ms)> {
        self.seen
            .values()
            .filter(|(_, since)| !Self::is_alive(*since, at))
            .map(|(lease, _)| (lease.instance.clone(), lease.until))
            .collect()
    }

    /// Whether a server other than `own` may be writing at this moment.
    pub fn others(&self, own: &str, at: Instant) -> bool {
        self.seen.values().any(|(lease, since)| lease.instance != own && Self::is_alive(*since, at))
    }

    /// Every server with a row and whether it is alive.
    pub fn servers(&self, at: Instant) -> Vec<(Lease, bool)> {
        let mut servers: Vec<(Lease, bool)> =
            self.seen.values().map(|(lease, since)| (lease.clone(), Self::is_alive(*since, at))).collect();
        servers.sort_by_key(|(lease, _)| lease.about.started_at);
        servers
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lease(instance: &str, until: i64) -> Lease {
        Lease { instance: instance.to_owned(), until: Ms::new(until), about: About::default() }
    }

    #[test]
    fn money_3_3_a_server_is_dead_after_45_seconds_without_a_new_until() {
        let start = Instant::now();
        let after = |seconds| start + Duration::from_secs(seconds);
        let mut seen = Liveness::default();
        seen.look(vec![lease("a", 100), lease("b", 100)], start);
        seen.look(vec![lease("a", 105), lease("b", 100)], after(44));
        assert!(seen.dead(after(44)).is_empty());
        seen.look(vec![lease("a", 110), lease("b", 100)], after(45));
        assert_eq!(seen.dead(after(45)), [("b".to_owned(), Ms::new(100))]);
        // It was only asleep: a new value brings it back at once.
        seen.look(vec![lease("a", 110), lease("b", 101)], after(46));
        assert!(seen.dead(after(46)).is_empty());
        // Its row went away: nothing to say about it any more.
        seen.look(vec![lease("a", 110)], after(47));
        assert!(!seen.others("a", after(47)));
    }

    #[test]
    fn money_3_3_wall_time_decides_nothing() {
        let start = Instant::now();
        let mut seen = Liveness::default();
        // A row whose `until` is long past, and one far in the future: both are only as old as our own look at them.
        seen.look(vec![lease("past", -1_000_000), lease("future", i64::MAX)], start);
        assert!(seen.dead(start).is_empty());
        assert_eq!(seen.dead(start + DEAD_AFTER).len(), 2);
    }

    #[test]
    fn another_live_server_is_noticed() {
        let start = Instant::now();
        let mut seen = Liveness::default();
        assert!(!seen.others("me", start));
        seen.look(vec![lease("me", 1), lease("other", 1)], start);
        assert!(seen.others("me", start));
        assert!(!seen.others("me", start + DEAD_AFTER), "a dead one does not slow us down");
        assert_eq!(seen.servers(start).iter().filter(|(_, alive)| *alive).count(), 2);
    }
}
