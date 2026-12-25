//! What a live page has to know when it connects, and again after it was away.

use blance_accounts::Customer;
use blance_common::Ms;
use blance_store::{Conn, StoreError, facts};

use crate::days::{HOUR, Span, hour_of};
use crate::log::{self, Query};
use crate::{RefusedGroup, Status};

/// The sentence above the floor of Home, without the rest of Home.
pub fn status(c: &Conn, who: &Customer) -> Result<Status, StoreError> {
    let is_new = !crate::home::was_used(c, who.user)?;
    crate::home::status(c, who, &facts::balance(c, who.user)?, is_new)
}

/// The groups of refused requests whose newest one came at `at` or later, the newest group first.
pub fn refused_since(c: &Conn, who: &Customer, at: Ms) -> Result<Vec<RefusedGroup>, StoreError> {
    let span = Span { from: hour_of(at), to: Ms::new(hour_of(c.now()).get() + HOUR) };
    let mut groups = log::refused(c, &Query::new(Some(who.user), span), None, 50)?;
    groups.retain(|group| group.at >= at);
    Ok(groups)
}

/// Whether anything that a page shows was changed at `at` or later: requests, refusals, keys, credit, payments.
pub fn changed_since(c: &Conn, who: &Customer, at: Ms) -> Result<bool, StoreError> {
    // Whatever ended moves the balance or stands among the newest: requests that ran for hours need no search.
    let sql = "SELECT EXISTS (SELECT 1 FROM (SELECT started_at, ended_at FROM requests INDEXED BY requests_user_time
                   WHERE user_id = ?1 ORDER BY started_at DESC LIMIT 100) WHERE coalesce(ended_at, started_at) >= ?2)
            OR EXISTS (SELECT 1 FROM refusals WHERE user_id = ?1 AND hour >= ?3 AND last_at >= ?2)
            OR EXISTS (SELECT 1 FROM ledger WHERE user_id = ?1 AND at >= ?2)
            OR EXISTS (SELECT 1 FROM api_keys WHERE user_id = ?1 AND state <> 'deleted' AND updated_at >= ?2)
            OR EXISTS (SELECT 1 FROM orders WHERE user_id = ?1 AND updated_at >= ?2)";
    Ok(c.prepare_cached(sql)?.query_row((who.user, at, hour_of(at)), |r| r.get(0))?)
}
