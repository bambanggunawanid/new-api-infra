use blance_common::Ms;
use blance_store::{Conn, StoreError};
use rusqlite::{Row, params_from_iter};

use super::{Query, Source};
use crate::cursor::Cursor;
use crate::days::{HOUR, hour_of};
use crate::sql::Where;

/// How much of a request a list needs.
pub(crate) trait Shape: Sized {
    /// What is joined to `requests r`.
    const JOINS: &str;

    /// The columns it reads.
    fn columns() -> String;

    fn read(row: &Row<'_>) -> rusqlite::Result<Self>;
    /// Its time and its public id.
    fn place(&self) -> Cursor;
}

/// The requests of a query after a place, the newest first, at most `limit`. Running ones stand at their place too, so
/// that nothing moves when they end.
pub(crate) fn rows<T: Shape>(c: &Conn, q: &Query, after: Option<&Cursor>, limit: usize) -> Result<Vec<T>, StoreError> {
    match q.source() {
        Source::Nothing => Ok(Vec::new()),
        Source::Running => {
            let mut rows = if q.ended { Vec::new() } else { running(c, q)? };
            rows.retain(|row: &T| {
                let place = row.place();
                after.is_none_or(|after| after.is_before(place.at, &place.tie))
            });
            rows.truncate(limit);
            Ok(rows)
        }
        Source::Odd(which) => {
            let conditions = q.of_odd(which);
            between(c, q, conditions, q.odd_index(), (q.span.from, q.span.to), after, limit)
        }
        // Every row of the index matches: read it from the newest on.
        Source::All if q.model.is_none() && q.provider.is_none() => {
            between(c, q, q.of_requests(), all_index(q), (q.span.from, q.span.to), after, limit)
        }
        Source::All => by_hours(c, q, after, limit, false),
        Source::Ok => by_hours(c, q, after, limit, true),
    }
}

fn all_index(q: &Query) -> &'static str {
    match (q.key, q.user) {
        (Some(_), _) => "requests_key_time",
        (None, Some(_)) => "requests_user_time",
        (None, None) => "requests_time",
    }
}

/// Rows that may be rare. The hourly totals say in which hours there are any, so that a model that was last used a month
/// ago is found without reading a month of other requests.
fn by_hours<T: Shape>(
    c: &Conn,
    q: &Query,
    after: Option<&Cursor>,
    limit: usize,
    only_ok: bool,
) -> Result<Vec<T>, StoreError> {
    let mut q = q.clone();
    if let Some(after) = after {
        q.span.to = q.span.to.min(Ms::new(after.at.get() + 1));
    }
    let q = &q;
    // Requests that run are in no total yet.
    let mut open: Vec<Ms> = if only_ok || q.ended { Vec::new() } else { running_hours(c, q)? };
    let conditions = q.of_hours();
    let having = if only_ok { "HAVING sum(h.requests) > sum(h.failed)" } else { "" };
    let sql =
        format!("SELECT h.hour FROM {} {} GROUP BY h.hour {having} ORDER BY h.hour DESC", q.hours(), conditions.text());
    let mut statement = c.prepare_cached(&sql)?;
    let mut hours = statement.query(params_from_iter(conditions.values()))?;
    let mut rows = Vec::new();
    let mut next: Option<Ms> = None;
    let mut ended = false;
    while rows.len() < limit {
        if next.is_none() && !ended {
            next = match hours.next()? {
                Some(row) => Some(row.get(0)?),
                None => {
                    ended = true;
                    None
                }
            };
        }
        // The later one of the two lists, once when it is in both.
        let Some(hour) = next.max(open.last().copied()) else { break };
        if next == Some(hour) {
            next = None;
        }
        open.retain(|other| *other != hour);
        let mut conditions = q.of_requests();
        if only_ok {
            conditions.fixed("r.state = 'ok'");
        }
        let span = (hour.max(q.span.from), Ms::new(hour.get() + HOUR).min(q.span.to));
        rows.extend(between::<T>(c, q, conditions, all_index(q), span, after, limit - rows.len())?);
    }
    Ok(rows)
}

/// Reads an index from one moment back to another.
fn between<T: Shape>(
    c: &Conn,
    q: &Query,
    mut conditions: Where,
    index: &str,
    (from, to): (Ms, Ms),
    after: Option<&Cursor>,
    limit: usize,
) -> Result<Vec<T>, StoreError> {
    debug_assert!(from >= q.span.from && to <= q.span.to);
    let to = after.map_or(to, |after| to.min(Ms::new(after.at.get() + 1)));
    conditions.and("r.started_at >= ?", from).and("r.started_at < ?", to);
    if let Some(after) = after {
        conditions.and("(r.started_at, r.public_id) < (?, ?)", after.at).add(&after.tie);
    }
    let sql = format!(
        "SELECT {} FROM requests r INDEXED BY {index} {} {}
         ORDER BY r.started_at DESC, r.public_id DESC LIMIT ?",
        T::columns(),
        T::JOINS,
        conditions.text()
    );
    conditions.add(i64::try_from(limit).unwrap_or(0));
    let mut statement = c.prepare_cached(&sql)?;
    let rows = statement.query_map(params_from_iter(conditions.values()), T::read)?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// The requests of a query that run now, the newest first. All holds together are never many: that table is read whole.
pub(crate) fn running<T: Shape>(c: &Conn, q: &Query) -> Result<Vec<T>, StoreError> {
    let conditions = of_running(q);
    let sql = format!(
        "SELECT {} FROM holds o CROSS JOIN requests r ON r.id = o.request_id {} {}
         ORDER BY r.started_at DESC, r.public_id DESC LIMIT 1000",
        T::columns(),
        T::JOINS,
        conditions.text()
    );
    let mut statement = c.prepare_cached(&sql)?;
    let rows = statement.query_map(params_from_iter(conditions.values()), T::read)?;
    Ok(rows.collect::<Result<_, _>>()?)
}

fn running_hours(c: &Conn, q: &Query) -> Result<Vec<Ms>, StoreError> {
    let conditions = of_running(q);
    let sql = format!(
        "SELECT r.started_at FROM holds o CROSS JOIN requests r ON r.id = o.request_id {} ORDER BY 1 LIMIT 1000",
        conditions.text()
    );
    let mut statement = c.prepare_cached(&sql)?;
    let times: Vec<Ms> =
        statement.query_map(params_from_iter(conditions.values()), |r| r.get(0))?.collect::<Result<_, _>>()?;
    let mut hours: Vec<Ms> = times.into_iter().map(hour_of).collect();
    hours.dedup();
    Ok(hours)
}

/// Conditions on `holds o` with `requests r`.
fn of_running(q: &Query) -> Where {
    let mut conditions = Where::default();
    conditions
        .maybe("o.user_id = ?", q.user)
        .maybe("o.key_id = ?", q.key)
        .maybe("r.model_id = ?", q.model.as_ref().map(|m| m.0))
        .maybe("r.provider_id = ?", q.provider)
        .and("r.started_at >= ?", q.span.from)
        .and("r.started_at < ?", q.span.to);
    conditions
}
