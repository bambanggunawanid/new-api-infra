//! For tests: which statements ran, how long each took and how much work it was. Behind the feature `trace`, which no
//! program asks for.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

use rusqlite::trace::{StmtRef, TraceEvent, TraceEventCodes};
use rusqlite::{Connection, StatementStatus};

use crate::StoreError;
use crate::lock::lock;

/// A statement that has ended.
#[derive(Clone, Debug)]
pub struct Ran {
    /// With its values filled in, so that `EXPLAIN QUERY PLAN` can be put before it.
    pub sql: String,
    pub took: Duration,
    /// How many steps of SQLite's machine the run took: the same number on every computer, whatever else it does.
    /// Exact when the statement also ran the last time that something was written down, else an average of its runs.
    pub steps: u64,
}

static RAN: Mutex<Option<Vec<Ran>>> = Mutex::new(None);
/// How often a statement had run on one connection, and all its steps until then.
type Counts = (u64, u64);
/// By the text of the statement, one entry for each connection that keeps it.
static SEEN: Mutex<Option<HashMap<String, Vec<Counts>>>> = Mutex::new(None);

/// Begins to write down what the readers of this process do.
pub fn start() {
    *lock(&RAN) = Some(Vec::new());
}

/// Ends it and hands over what was written down.
pub fn stop() -> Vec<Ran> {
    lock(&RAN).take().unwrap_or_default()
}

/// Steps of the run that has just ended. A statement that is kept for the next time counts on.
fn steps(statement: &StmtRef<'_>) -> u64 {
    let count = |what| u64::from(statement.get_status(what).cast_unsigned());
    let (runs, all) = (count(StatementStatus::Run).max(1), count(StatementStatus::VmStep));
    let mut seen = lock(&SEEN);
    let kept = seen.get_or_insert_default().entry(statement.sql().into_owned()).or_default();
    let before = kept.iter().position(|(r, a)| r + 1 == runs && *a <= all).map(|at| kept.swap_remove(at).1);
    kept.push((runs, all));
    match before {
        Some(before) => all - before,
        None => all / runs,
    }
}

pub(crate) fn watch(c: &mut Connection) -> Result<(), StoreError> {
    let heard = |event: TraceEvent<'_>| {
        if let (TraceEvent::Profile(statement, took), Some(ran)) = (event, lock(&RAN).as_mut()) {
            let sql = statement.expanded_sql().unwrap_or_else(|| statement.sql().into_owned());
            // The thread that compares snapshots reads all the time, whatever a test asks.
            if std::thread::current().name() != Some("db-watcher") {
                ran.push(Ran { sql, took, steps: steps(&statement) });
            }
        }
    };
    Ok(c.trace_v2(TraceEventCodes::SQLITE_TRACE_PROFILE, Some(heard))?)
}
