use blance_accounts::Operator;
use blance_common::{Id, Key, Ms, ProviderId, Req, UserId, wib};
use blance_money::Micros;
use blance_shapes::RequestRow;
use blance_store::{Conn, StoreError, facts};
use rusqlite::{OptionalExtension as _, Row};
use serde::Serialize;

use super::{find_customer, jakarta};
use crate::cursor::MOST_ROWS;
use crate::days::Span;
use crate::log::{self, Cause, Query, Shape, StateFilter};
use crate::receipt::{self, RequestDetail};
use crate::requests::{Totals, model_row};
use crate::{Cursor, Part, Period, Who};

/// What the address of the page asks for (PAR-162).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogFilter {
    /// Days in Jakarta.
    pub period: Period,
    /// Id, user name or complete address. Somebody who does not exist has no requests.
    pub customer: String,
    pub key: Option<Id<Key>>,
    pub model: Option<String>,
    pub provider: Option<i64>,
    pub state: Option<StateFilter>,
    pub cause: Option<String>,
}

impl Default for LogFilter {
    fn default() -> Self {
        Self {
            period: Period::Last(1),
            customer: String::new(),
            key: None,
            model: None,
            provider: None,
            state: None,
            cause: None,
        }
    }
}

/// A request of anybody.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct LogRow {
    #[serde(flatten)]
    pub request: RequestRow,
    pub tile: u32,
    pub customer: Who,
    pub provider: String,
    /// What it cost us.
    pub provider_cost_idr_micro: Micros,
    /// What could not be charged.
    pub absorbed_idr_micro: Micros,
}

impl Shape for LogRow {
    const JOINS: &str = "JOIN api_keys k ON k.id = r.key_id JOIN models m ON m.id = r.model_id
         JOIN users u ON u.id = r.user_id JOIN providers p ON p.id = r.provider_id";

    fn columns() -> String {
        format!("{}, k.tile, u.public_id, u.username, p.name, r.provider_cost, r.absorbed", facts::REQUEST_COLUMNS)
    }

    fn read(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            request: facts::read_request(row)?,
            tile: row.get(18)?,
            customer: Who { id: row.get(19)?, name: row.get(20)? },
            provider: row.get(21)?,
            provider_cost_idr_micro: row.get(22)?,
            absorbed_idr_micro: row.get(23)?,
        })
    }

    fn place(&self) -> Cursor {
        Cursor::new(self.request.at, self.request.id.to_string())
    }
}

/// A page of the log.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct LogPage {
    pub span: Span,
    pub totals: Totals,
    pub rows: Vec<LogRow>,
    #[serde(serialize_with = "crate::requests::as_text")]
    pub next: Option<Cursor>,
    /// Why requests failed or were refused, the most frequent first. The keys are those of any customer.
    pub causes: Vec<Cause>,
}

/// Requests of all customers, the newest first. Refused ones are only counted: they have no rows of their own.
pub fn log(
    c: &Conn,
    _: &Operator,
    filter: &LogFilter,
    after: Option<&Cursor>,
    limit: usize,
) -> Result<LogPage, StoreError> {
    let text = filter.customer.trim();
    let user = if text.is_empty() { None } else { Some(find_customer(c, text)?.unwrap_or(UserId(-1))) };
    let span = filter.period.span(&jakarta(), c.now(), c.settings().requests_from);
    let mut query = Query::new(user, span);
    query.key = match filter.key {
        Some(id) => Some(
            c.prepare_cached("SELECT id FROM api_keys WHERE public_id = ?1")?
                .query_row([id], |r| r.get(0))
                .optional()?
                .unwrap_or(blance_common::KeyId(-1)),
        ),
        None => None,
    };
    query.model = filter.model.as_deref().map(|slug| model_row(c, slug)).transpose()?;
    query.provider = filter.provider.map(ProviderId);
    query.state = filter.state;
    query.cause.clone_from(&filter.cause);

    let limit = limit.clamp(1, MOST_ROWS);
    let Part { rows, next } = Part::cut(log::rows::<LogRow>(c, &query, after, limit + 1)?, limit, LogRow::place);
    let is_open = matches!(filter.state, None | Some(StateFilter::Running)) && filter.cause.is_none();
    let running = if is_open {
        let all = Query { state: None, cause: None, ..query.clone() };
        log::running::<LogRow>(c, &all)?.len()
    } else {
        0
    };
    let mut totals = Totals { running: running as u64, ..Totals::default() };
    for hour in log::hourly(c, &query)?.values() {
        log::sum_up(&mut totals.usage, &hour.usage);
        totals.refused += hour.refused;
    }
    Ok(LogPage { span, totals, rows, next, causes: log::causes(c, &query, 20)? })
}

/// The newest requests of one customer.
pub(super) fn newest_of(c: &Conn, user: UserId, limit: usize) -> Result<Vec<LogRow>, StoreError> {
    let span = Span { from: Ms::new(0), to: wib::next_day(c.now()) };
    log::rows(c, &Query::new(Some(user), span), None, limit)
}

/// One request of anybody, with what only operators see.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct OpsRequest {
    #[serde(flatten)]
    pub detail: RequestDetail,
    pub customer: Who,
    pub provider: String,
    pub provider_cost_idr_micro: Micros,
    pub absorbed_idr_micro: Micros,
    /// The provider's id of the request, for a question to them.
    pub upstream_id: Option<String>,
    /// Our own time before it was sent, microseconds.
    pub core_us: Option<i64>,
    pub country: Option<String>,
}

/// One request by its id.
pub fn request(c: &Conn, _: &Operator, id: Id<Req>) -> Result<OpsRequest, StoreError> {
    let detail = receipt::of_anybody(c, id)?;
    let sql = "SELECT u.public_id, u.username, p.name, r.provider_cost, r.absorbed, r.upstream_id, r.core_us, r.country
               FROM requests r JOIN users u ON u.id = r.user_id JOIN providers p ON p.id = r.provider_id
               WHERE r.public_id = ?1";
    Ok(c.prepare_cached(sql)?.query_row([id], |r| {
        Ok(OpsRequest {
            detail,
            customer: Who { id: r.get(0)?, name: r.get(1)? },
            provider: r.get(2)?,
            provider_cost_idr_micro: r.get(3)?,
            absorbed_idr_micro: r.get(4)?,
            upstream_id: r.get(5)?,
            core_us: r.get(6)?,
            country: r.get(7)?,
        })
    })?)
}
