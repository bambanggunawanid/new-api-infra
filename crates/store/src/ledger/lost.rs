use std::collections::HashSet;
use std::time::Duration;

use blance_common::{Id, Ms, Req, RequestId};

use super::settle::lose;
use crate::{Conn, StoreError, Tx};

/// Holds that are released in one transaction.
const PORTION: u32 = 500;
/// A hold younger than this may belong to a request that is only just starting.
const YOUNG: Duration = Duration::from_secs(60);

/// Releases the holds of a dead server, at most 500 at a time: cost 0, state `lost` (3.3). Returns how many; call it again
/// until that is 0. It never touches the holds of this server.
///
/// Who is dead is decided by [`Store::release_lost`](crate::Store::release_lost), which calls this.
pub fn release_lost(tx: &Tx, instance: &str) -> Result<u64, StoreError> {
    if instance == tx.instance() {
        return Ok(0);
    }
    let requests: Vec<RequestId> = {
        let mut statement = tx.prepare_cached("SELECT request_id FROM holds WHERE instance = ?1 LIMIT ?2")?;
        statement.query_map((instance, PORTION), |r| r.get(0))?.collect::<Result<_, _>>()?
    };
    let mut released = 0;
    for request in requests {
        released += u64::from(lose(tx, request)?.is_some());
    }
    Ok(released)
}

/// Closes this server's own holds that nobody looks after any more: older than a minute and not in `known`, which must
/// have every running request and every settlement that waits. That must never happen, so the operators are told.
///
/// [`Store::release_forgotten`](crate::Store::release_forgotten) adds the waiting settlements by itself.
pub fn release_forgotten(tx: &Tx, known: &HashSet<RequestId>) -> Result<Vec<Id<Req>>, StoreError> {
    let holds: Vec<RequestId> = {
        let sql = "SELECT request_id FROM holds WHERE instance = ?1 AND created_at < ?2";
        let mut statement = tx.prepare_cached(sql)?;
        statement.query_map((tx.instance(), tx.now().minus(YOUNG)), |r| r.get(0))?.collect::<Result<_, _>>()?
    };
    let mut released = Vec::new();
    for request in holds.into_iter().filter(|request| !known.contains(request)).take(500) {
        released.extend(lose(tx, request)?);
    }
    for id in &released {
        tx.alert(format!("forgotten:{id}"), format!("Request {id} held credit, but no request was running."));
    }
    Ok(released)
}

/// How many holds there are and when the oldest one was made: `holds_open`, `holds_oldest_seconds`.
pub fn open_holds(c: &Conn) -> Result<(u64, Option<Ms>), StoreError> {
    let sql = "SELECT count(*), min(created_at) FROM holds";
    Ok(c.prepare_cached(sql)?.query_row((), |r| Ok((crate::rows::count(r, 0)?, r.get(1)?)))?)
}
