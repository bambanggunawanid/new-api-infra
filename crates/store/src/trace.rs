//! For tests: which statements ran and how long each took. Behind the feature `trace`, which no program asks for.

use std::sync::Mutex;
use std::time::Duration;

use rusqlite::Connection;
use rusqlite::trace::{TraceEvent, TraceEventCodes};

use crate::StoreError;
use crate::lock::lock;

/// A statement that has ended.
#[derive(Clone, Debug)]
pub struct Ran {
    /// With its values filled in, so that `EXPLAIN QUERY PLAN` can be put before it.
    pub sql: String,
    pub took: Duration,
}

static RAN: Mutex<Option<Vec<Ran>>> = Mutex::new(None);

/// Begins to write down what the readers of this process do.
pub fn start() {
    *lock(&RAN) = Some(Vec::new());
}

/// Ends it and hands over what was written down.
pub fn stop() -> Vec<Ran> {
    lock(&RAN).take().unwrap_or_default()
}

pub(crate) fn watch(c: &mut Connection) -> Result<(), StoreError> {
    let heard = |event: TraceEvent<'_>| {
        if let (TraceEvent::Profile(statement, took), Some(ran)) = (event, lock(&RAN).as_mut()) {
            let sql = statement.expanded_sql().unwrap_or_else(|| statement.sql().into_owned());
            // The thread that compares snapshots reads all the time, whatever a test asks.
            if std::thread::current().name() != Some("db-watcher") {
                ran.push(Ran { sql, took });
            }
        }
    };
    Ok(c.trace_v2(TraceEventCodes::SQLITE_TRACE_PROFILE, Some(heard))?)
}
