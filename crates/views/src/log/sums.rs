use std::collections::BTreeMap;

use blance_common::{Id, Key, KeyId, Ms};
use blance_money::Micros;
use blance_shapes::Usage;
use blance_shapes::codes::Code;
use blance_store::facts::BROUGHT_NOTHING;
use blance_store::{Conn, StoreError};
use rusqlite::{OptionalExtension as _, Row, params_from_iter};
use serde::Serialize;

use super::{CODE, Odd, Query, Source, StateFilter};
use crate::sql::{Where, count, sum};

/// What happened in one hour.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Hourly {
    pub usage: Usage,
    /// Requests that were refused before they began.
    pub refused: u64,
}

pub(crate) type ByHour = BTreeMap<Ms, Hourly>;

/// Adds one sum to another.
pub(crate) fn sum_up(to: &mut Usage, more: &Usage) {
    to.requests += more.requests;
    to.failed += more.failed;
    to.input_tokens += more.input_tokens;
    to.cached_tokens += more.cached_tokens;
    to.output_tokens += more.output_tokens;
    to.cost_idr_micro = to.cost_idr_micro.saturating_add(more.cost_idr_micro);
}

fn less(from: &mut Usage, part: &Usage) {
    from.requests = from.requests.saturating_sub(part.requests);
    from.failed = from.failed.saturating_sub(part.failed);
    from.input_tokens = from.input_tokens.saturating_sub(part.input_tokens);
    from.cached_tokens = from.cached_tokens.saturating_sub(part.cached_tokens);
    from.output_tokens = from.output_tokens.saturating_sub(part.output_tokens);
    from.cost_idr_micro = from.cost_idr_micro.minus_or_zero(part.cost_idr_micro);
}

/// Six columns from `at` on: requests, failed, input, read, output, cost.
pub(crate) fn usage(row: &Row<'_>, at: usize) -> rusqlite::Result<Usage> {
    Ok(Usage {
        requests: count(row, at)?,
        failed: count(row, at + 1)?,
        input_tokens: count(row, at + 2)?,
        cached_tokens: count(row, at + 3)?,
        output_tokens: count(row, at + 4)?,
        cost_idr_micro: sum(row, at + 5)?,
    })
}

/// The columns that [`usage`] reads, from `usage_hours h`.
pub(crate) const SUMS: &str =
    "sum(h.requests), sum(h.failed), sum(h.tokens_in), sum(h.tokens_read), sum(h.tokens_out), sum(h.cost)";

/// Exactly the requests of a query that have ended, and what was refused, by hour. Hours without either are left out.
pub(crate) fn hourly(c: &Conn, q: &Query) -> Result<ByHour, StoreError> {
    let whole = match q.source() {
        Source::All | Source::Ok => finished(c, q)?,
        _ => ByHour::new(),
    };
    hourly_of(c, q, whole)
}

/// [`hourly`] when [`finished`] is known already.
pub(crate) fn hourly_of(c: &Conn, q: &Query, mut hours: ByHour) -> Result<ByHour, StoreError> {
    match q.source() {
        Source::All => {}
        Source::Nothing | Source::Running => hours.clear(),
        Source::Ok => {
            for (hour, part) in odd(c, q, Odd::Every)? {
                if let Some(whole) = hours.get_mut(&hour) {
                    less(&mut whole.usage, &part);
                }
            }
            hours.retain(|_, hour| hour.usage.requests > 0);
        }
        Source::Odd(which) => {
            hours.clear();
            for (hour, usage) in odd(c, q, which)? {
                hours.entry(hour).or_default().usage = usage;
            }
        }
    }
    for hour in hours.values_mut() {
        hour.refused = 0;
    }
    if q.wants_refused() {
        let conditions = q.of_refusals();
        let index = if q.user.is_none() { "INDEXED BY refusals_hour" } else { "" };
        let sql = format!("SELECT f.hour, sum(f.count) FROM refusals f {index} {} GROUP BY f.hour", conditions.text());
        let mut statement = c.prepare_cached(&sql)?;
        let mut found = statement.query(params_from_iter(conditions.values()))?;
        while let Some(row) = found.next()? {
            hours.entry(row.get(0)?).or_default().refused = count(row, 1)?;
        }
    }
    Ok(hours)
}

/// The requests that ended, by hour, whatever state or cause the query asks for.
pub(crate) fn finished(c: &Conn, q: &Query) -> Result<ByHour, StoreError> {
    let mut hours = ByHour::new();
    let conditions = q.of_hours();
    // For everybody and more than some days it is faster to go from customer to customer: see `ops::margin`.
    let from = match (q.user, q.key) {
        (None, None) if q.span.to.get() - q.span.from.get() > 48 * crate::days::HOUR => {
            "users u CROSS JOIN usage_hours h ON h.user_id = u.id"
        }
        (None, None) => "usage_hours h INDEXED BY usage_hours_hour",
        _ => q.hours(),
    };
    let sql = format!("SELECT h.hour, {SUMS} FROM {from} {} GROUP BY h.hour", conditions.text());
    let mut statement = c.prepare_cached(&sql)?;
    let mut found = statement.query(params_from_iter(conditions.values()))?;
    while let Some(row) = found.next()? {
        hours.entry(row.get(0)?).or_default().usage = usage(row, 1)?;
    }
    Ok(hours)
}

/// Requests that ended in another way than `ok`, by hour.
fn odd(c: &Conn, q: &Query, which: Odd) -> Result<Vec<(Ms, Usage)>, StoreError> {
    let mut conditions = q.of_odd(which);
    conditions.and("r.started_at >= ?", q.span.from).and("r.started_at < ?", q.span.to);
    let sql = format!(
        "SELECT r.started_at - r.started_at % 3600000, count(*), sum({BROUGHT_NOTHING}),
                sum(r.tokens_plain + r.tokens_write_5m + r.tokens_write_1h + r.tokens_read), sum(r.tokens_read),
                sum(r.tokens_out), sum(r.cost)
         FROM requests r INDEXED BY {} {} GROUP BY 1",
        q.odd_index(),
        conditions.text()
    );
    let mut statement = c.prepare_cached(&sql)?;
    let found = statement.query_map(params_from_iter(conditions.values()), |r| Ok((r.get(0)?, usage(r, 1)?)))?;
    Ok(found.collect::<Result<_, _>>()?)
}

/// How many requests of a query each key sent in each hour, refused ones included. Those that run are not counted.
pub(crate) fn by_key(c: &Conn, q: &Query) -> Result<Vec<(Ms, KeyId, u64)>, StoreError> {
    let mut found: BTreeMap<(Ms, KeyId), u64> = BTreeMap::new();
    let mut read = |sql: &str, conditions: &Where, takes: bool| -> Result<(), StoreError> {
        let mut statement = c.prepare_cached(sql)?;
        let mut rows = statement.query(params_from_iter(conditions.values()))?;
        while let Some(row) = rows.next()? {
            let sum = found.entry((row.get(0)?, row.get(1)?)).or_default();
            let times = count(row, 2)?;
            *sum = if takes { sum.saturating_sub(times) } else { *sum + times };
        }
        Ok(())
    };
    let source = q.source();
    if matches!(source, Source::All | Source::Ok) {
        let hours = q.of_hours();
        let sql = format!("SELECT h.hour, h.key_id, sum(h.requests) FROM {} {} GROUP BY 1, 2", q.hours(), hours.text());
        read(&sql, &hours, false)?;
    }
    if let Some(which) = match source {
        Source::Ok => Some(Odd::Every),
        Source::Odd(which) => Some(which),
        _ => None,
    } {
        let mut odd = q.of_odd(which);
        odd.and("r.started_at >= ?", q.span.from).and("r.started_at < ?", q.span.to);
        let sql = format!(
            "SELECT r.started_at - r.started_at % 3600000, r.key_id, count(*) FROM requests r INDEXED BY {} {} GROUP BY 1, 2",
            q.odd_index(),
            odd.text()
        );
        read(&sql, &odd, matches!(q.source(), Source::Ok))?;
    }
    if q.wants_refused() {
        let refusals = q.of_refusals();
        let sql = format!("SELECT f.hour, f.key_id, sum(f.count) FROM refusals f {} GROUP BY 1, 2", refusals.text());
        read(&sql, &refusals, false)?;
    }
    Ok(found.into_iter().map(|((hour, key), times)| (hour, key, times)).collect())
}

/// A cause as the database gives it: code, key, how often, the newest moment, its model and what was left then.
type Found = (String, Option<KeyId>, u64, Ms, String, Option<Micros>);

/// Why requests failed or were refused, and what helps.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Cause {
    pub code: String,
    pub times: u64,
    /// The newest one.
    pub at: Ms,
    /// `None`: many different keys at once.
    pub key_id: Option<Id<Key>>,
    pub key_name: String,
    pub tile: u32,
    /// Of the newest one. Empty: it is not one of ours.
    pub model: String,
    /// What was left at the newest one, when it was refused for want of money.
    pub left_idr_micro: Option<Micros>,
    /// One sentence about it, from the list of codes.
    pub says: &'static str,
    /// What to do, from the list of codes.
    pub fix: &'static str,
}

/// The causes of everything in a query that failed or was refused, for each key, the most frequent first. A query about
/// requests that ended in another way has none.
pub(crate) fn causes(c: &Conn, q: &Query, limit: usize) -> Result<Vec<Cause>, StoreError> {
    if !matches!(q.state, None | Some(StateFilter::Failed | StateFilter::Refused)) {
        return Ok(Vec::new());
    }
    let failed = Query { state: Some(StateFilter::Failed), ..q.clone() };
    let mut found: Vec<Found> = Vec::new();
    let mut conditions = failed.of_odd(Odd::Failed);
    conditions.and("r.started_at >= ?", q.span.from).and("r.started_at < ?", q.span.to);
    // The columns beside max() come from the newest row.
    let sql = format!(
        "SELECT {CODE}, r.key_id, count(*), max(r.started_at), (SELECT slug FROM models WHERE id = r.model_id), NULL
         FROM requests r INDEXED BY {} {} GROUP BY 1, 2",
        q.odd_index(),
        conditions.text()
    );
    if q.state != Some(StateFilter::Refused) {
        read_causes(c, &sql, &conditions, &mut found)?;
    }
    if failed.wants_refused() {
        let conditions = failed.of_refusals();
        let sql = format!(
            "SELECT f.code, f.key_id, sum(f.count), max(f.last_at), f.model, f.last_left
             FROM refusals f {} GROUP BY 1, 2",
            conditions.text()
        );
        read_causes(c, &sql, &conditions, &mut found)?;
    }
    found.sort_by_key(|cause| std::cmp::Reverse((cause.2, cause.3)));
    found.truncate(limit);
    let mut key = c.prepare_cached("SELECT public_id, name, tile FROM api_keys WHERE id = ?1")?;
    let mut causes = Vec::with_capacity(found.len());
    for (code, row, times, at, model, left_idr_micro) in found {
        let named = match row {
            Some(row) => key.query_row([row], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).optional()?,
            None => None,
        };
        let (key_id, key_name, tile): (Option<Id<Key>>, String, u32) =
            named.map_or((None, String::new(), 0), |(id, name, tile)| (Some(id), name, tile));
        let (says, fix) = explain(&code);
        causes.push(Cause { code, times, at, key_id, key_name, tile, model, left_idr_micro, says, fix });
    }
    Ok(causes)
}

fn read_causes(c: &Conn, sql: &str, conditions: &Where, into: &mut Vec<Found>) -> Result<(), StoreError> {
    let mut statement = c.prepare_cached(sql)?;
    let rows = statement.query_map(params_from_iter(conditions.values()), |r| {
        Ok((r.get(0)?, r.get(1)?, count(r, 2)?, r.get(3)?, r.get(4)?, r.get(5)?))
    })?;
    for row in rows {
        into.push(row?);
    }
    Ok(())
}

/// The sentence and the advice for a code. An unknown one comes from a newer server, or stands for many different ones.
pub(crate) fn explain(code: &str) -> (&'static str, &'static str) {
    match Code::parse(code) {
        Some(code) => (code.info().says, code.info().fix),
        None => ("These requests were refused for different reasons.", "Open the requests of each key."),
    }
}
