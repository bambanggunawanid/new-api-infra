use blance_accounts::Operator;
use blance_common::{Ms, ProviderId};
use blance_money::Micros;
use blance_store::names::ProviderState;
use blance_store::{Conn, StoreError};
use rusqlite::OptionalExtension as _;
use serde::Serialize;

use super::health::{newest_minute, quarters};
use super::last_days;
use super::margin::{MarginRow, Month, add_up, by_provider, short};
use super::orders::paid;
use super::tasks::{Task, tasks};
use crate::days::{HOUR, MINUTE, Span};
use crate::sql::count;

/// The first page of the operators (PAR-121 to 125).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Today {
    pub now: Ms,
    pub came_in: CameIn,
    pub work: Work,
    /// Today, in Jakarta.
    pub today: MarginRow,
    /// The last seven days.
    pub week: MarginRow,
    pub month: Month,
    pub month_sums: MarginRow,
    pub fees_idr_micro: Micros,
    pub refunds_idr_micro: Micros,
    /// For some spending of the month no cost is known.
    pub cost_is_missing: bool,
    pub customers: u64,
    pub new_today: u64,
    pub new_this_week: u64,
    pub new_this_month: u64,
    /// Requests that were refused before they began: today, in seven days and this month. They are not part of `requests`.
    pub refused: [u64; 3],
    /// The owner's own accounts, which may use providers without approval. At most five.
    pub internal: Vec<String>,
    pub providers: Vec<ProviderToday>,
    /// What needs somebody, the most urgent first.
    pub tasks: Vec<Task>,
}

/// Payments of today.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct CameIn {
    pub sum_idr_micro: Micros,
    pub payments: u64,
    /// Each hour of the day until now.
    pub hours: Vec<Micros>,
    /// The newest payment of an earlier day, when none came today.
    pub last: Option<(Ms, Micros)>,
}

/// What happens at this moment.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Work {
    pub running: u64,
    pub held_idr_micro: Micros,
    /// Requests that began in the last five minutes, for one minute.
    pub per_minute: u64,
}

/// How a provider does.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ProviderToday {
    pub id: i64,
    pub name: String,
    pub state: ProviderState,
    pub state_reason: Option<String>,
    pub approved: bool,
    pub requests_today: u64,
    pub failed_today: u64,
    /// Time to the first token, 95 of 100 requests, milliseconds; in the last hour, and by quarter of an hour.
    pub first_token_ms: Option<i64>,
    pub first_token_day: Vec<(Ms, i64)>,
    /// This month: what customers paid for its answers, and what it charges us.
    pub spent_idr_micro: Micros,
    pub cost_idr_micro: Micros,
}

/// Today.
///
/// Warnings that come from the configuration and not from the database (sandbox mode, mail switched off, wrong
/// settings) are added by whoever holds it.
pub fn today(c: &Conn, _: &Operator) -> Result<Today, StoreError> {
    let now = c.now();
    let month = Month::of(now);
    let day = last_days(now, 1);
    let month_span = Span { from: month.from, to: day.to };
    let [by_provider, week] = by_provider(c, month_span, last_days(now, 7))?;
    let today = short(c, day, None)?;
    let paid = paid(c, Span { from: month.from, to: month.to })?;
    let joined = |since: Ms| -> Result<u64, StoreError> {
        let sql = "SELECT count(*) FROM users WHERE created_at >= ?1";
        Ok(c.prepare_cached(sql)?.query_row([since], |r| count(r, 0))?)
    };
    let internal = c
        .prepare_cached("SELECT username FROM users WHERE internal = 1 AND state <> 'erased' ORDER BY id LIMIT 20")?
        .query_map((), |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    let providers = providers(c, day, &by_provider)?;
    let cost_of =
        |id: ProviderId| Ok(providers.iter().find(|p| p.id == id.0).map_or(Micros::ZERO, |p| p.cost_idr_micro));
    Ok(Today {
        now,
        came_in: came_in(c, day)?,
        work: work(c)?,
        week: add_up(&week),
        month,
        month_sums: add_up(&by_provider),
        fees_idr_micro: paid.fees,
        refunds_idr_micro: paid.taken_back,
        cost_is_missing: by_provider.iter().any(MarginRow::cost_is_missing),
        customers: c.prepare_cached("SELECT count(*) FROM users")?.query_row((), |r| count(r, 0))?,
        new_today: joined(day.from)?,
        new_this_week: joined(last_days(now, 7).from)?,
        new_this_month: joined(month.from)?,
        refused: [refused(c, day.from)?, refused(c, last_days(now, 7).from)?, refused(c, month.from)?],
        internal,
        tasks: tasks(c, cost_of, today.absorbed_idr_micro)?,
        providers,
        today,
    })
}

fn came_in(c: &Conn, day: Span) -> Result<CameIn, StoreError> {
    let mut statement = c.prepare_cached(
        "SELECT (at - ?1) / 3600000, sum(amount), count(*) FROM ledger
         WHERE at >= ?1 AND at < ?2 AND kind = 'topup' GROUP BY 1",
    )?;
    let hour = usize::try_from((c.now().get() - day.from.get()) / HOUR).unwrap_or(0).min(23);
    let mut came_in =
        CameIn { sum_idr_micro: Micros::ZERO, payments: 0, hours: vec![Micros::ZERO; hour + 1], last: None };
    let mut rows = statement.query((day.from, day.to))?;
    while let Some(row) = rows.next()? {
        let amount: Micros = row.get(1)?;
        came_in.sum_idr_micro += amount;
        came_in.payments += count(row, 2)?;
        if let Some(of) = usize::try_from(row.get::<_, i64>(0)?).ok().and_then(|n| came_in.hours.get_mut(n)) {
            *of += amount;
        }
    }
    if came_in.payments == 0 {
        let sql = "SELECT at, amount FROM ledger WHERE kind = 'topup' AND at < ?1 ORDER BY at DESC LIMIT 1";
        came_in.last = c.prepare_cached(sql)?.query_row([day.from], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
    }
    Ok(came_in)
}

fn refused(c: &Conn, since: Ms) -> Result<u64, StoreError> {
    let sql = "SELECT sum(count) FROM refusals INDEXED BY refusals_hour WHERE hour >= ?1";
    Ok(c.prepare_cached(sql)?.query_row([since], |r| count(r, 0))?)
}

fn work(c: &Conn) -> Result<Work, StoreError> {
    let sql = "SELECT count(*), sum(amount), (SELECT count(*) FROM requests WHERE started_at >= ?1) FROM holds";
    let since = c.now().get() - 5 * MINUTE;
    Ok(c.prepare_cached(sql)?.query_row([since], |r| {
        Ok(Work { running: count(r, 0)?, held_idr_micro: crate::sql::sum(r, 1)?, per_minute: count(r, 2)?.div_ceil(5) })
    })?)
}

fn providers(c: &Conn, day: Span, month: &[MarginRow]) -> Result<Vec<ProviderToday>, StoreError> {
    let catalogue = c.catalogue();
    let mut providers = Vec::new();
    for provider in catalogue.providers.iter().filter(|p| p.state != ProviderState::Deleted) {
        let today = short(c, day, Some(provider.id))?;
        let of_month = month.iter().find(|row| row.name == provider.id.0.to_string());
        let speed = format!("first_byte_p95_ms:{}", provider.id.0);
        providers.push(ProviderToday {
            id: provider.id.0,
            name: provider.name.clone(),
            state: provider.state,
            state_reason: provider.state_reason.clone(),
            approved: provider.approval_ref.is_some(),
            requests_today: today.requests,
            failed_today: today.failed,
            first_token_ms: newest_minute(c, &speed)?,
            first_token_day: quarters(c, &speed)?,
            spent_idr_micro: of_month.map_or(Micros::ZERO, |row| row.spent_idr_micro),
            cost_idr_micro: of_month.map_or(Micros::ZERO, |row| row.cost_idr_micro),
        });
    }
    providers.sort_by_key(|p| std::cmp::Reverse(p.cost_idr_micro));
    Ok(providers)
}
