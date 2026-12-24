//! The list of requests with everything around it: totals for exactly the filter, days, bars, causes (PAR-063 to 073).

use blance_accounts::Customer;
use blance_common::{Id, Key, KeyId, ModelId, Ms, Zone};
use blance_money::Micros;
use blance_shapes::{RequestRow, Usage};
use blance_store::{Conn, StoreError, facts};
use rusqlite::{OptionalExtension as _, Row};
use serde::Serialize;

use crate::cursor::MOST_ROWS;
use crate::days::{Days, HOUR, Span, date};
use crate::log::{self, ByHour, Cause, Query, RefusedGroup, Shape, StateFilter};
use crate::{Cursor, Part, Period};

/// What the address of the page asks for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RequestFilter {
    pub period: Period,
    /// By id and not by name: two keys may have the same one (PAR-072). A deleted key works too.
    pub key: Option<Id<Key>>,
    /// The id of a model, `claude-sonnet-5-6`.
    pub model: Option<String>,
    pub state: Option<StateFilter>,
    /// The code of a failure or a refusal.
    pub cause: Option<String>,
    /// The rows are only those that have ended. A page that shows what runs above its list does not repeat it in there,
    /// and has as many rows as it says.
    pub ended: bool,
}

impl Default for RequestFilter {
    fn default() -> Self {
        Self { period: Period::WEEK, key: None, model: None, state: None, cause: None, ended: false }
    }
}

impl RequestFilter {
    /// Puts row numbers in the place of public ids. What does not exist, or belongs to somebody else, matches nothing.
    pub(crate) fn query(&self, c: &Conn, who: &Customer) -> Result<Query, StoreError> {
        let key = match self.key {
            Some(id) => Some(
                c.prepare_cached("SELECT id FROM api_keys WHERE public_id = ?1 AND user_id = ?2")?
                    .query_row((id, who.user), |r| r.get(0))
                    .optional()?
                    .unwrap_or(KeyId(-1)),
            ),
            None => None,
        };
        let span = self.period.span(&who.zone, c.now(), first_moment(c, who)?);
        let model = self.model.as_deref().map(|slug| model_row(c, slug)).transpose()?;
        let mut query = Query::new(Some(who.user), span);
        (query.key, query.model, query.state) = (key, model, self.state);
        query.cause.clone_from(&self.cause);
        query.ended = self.ended;
        Ok(query)
    }
}

/// Nothing of this account is older: requests go after 400 days, and there were none before the account.
pub(crate) fn first_moment(c: &Conn, who: &Customer) -> Result<Ms, StoreError> {
    let made: Ms =
        c.prepare_cached("SELECT created_at FROM users WHERE id = ?1")?.query_row([who.user], |r| r.get(0))?;
    Ok(crate::days::hour_of(made).max(c.settings().requests_from))
}

/// The hour in which the account was made. Ledger and hourly totals reach back to it.
pub(crate) fn first_of_account(c: &Conn, who: &Customer) -> Result<Ms, StoreError> {
    let made: Ms =
        c.prepare_cached("SELECT created_at FROM users WHERE id = ?1")?.query_row([who.user], |r| r.get(0))?;
    Ok(crate::days::hour_of(made))
}

pub(crate) fn model_row(c: &Conn, slug: &str) -> Result<(ModelId, String), StoreError> {
    let row = c.prepare_cached("SELECT id FROM models WHERE slug = ?1")?.query_row([slug], |r| r.get(0)).optional()?;
    Ok((row.unwrap_or(ModelId(-1)), slug.to_owned()))
}

/// A request in a list, with the pattern of its key.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct RequestLine {
    #[serde(flatten)]
    pub request: RequestRow,
    pub tile: u32,
}

impl Shape for RequestLine {
    const JOINS: &str = facts::REQUEST_JOINS;

    fn columns() -> String {
        format!("{}, k.tile", facts::REQUEST_COLUMNS)
    }

    fn read(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self { request: facts::read_request(row)?, tile: row.get(18)? })
    }

    fn place(&self) -> Cursor {
        Cursor::new(self.request.at, self.request.id.to_string())
    }
}

/// A row of the list.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum Entry {
    Request(RequestLine),
    /// Has `times`, which a request does not.
    Refused(RefusedGroup),
}

impl Entry {
    pub(crate) fn place(&self) -> Cursor {
        match self {
            Self::Request(line) => line.place(),
            Self::Refused(group) => group.place(),
        }
    }

    /// The newest moment it is about.
    pub fn at(&self) -> Ms {
        match self {
            Self::Request(line) => line.request.at,
            Self::Refused(group) => group.at,
        }
    }
}

/// Requests and refused groups in one list, the newest first.
pub(crate) fn entries(c: &Conn, q: &Query, after: Option<&Cursor>, limit: usize) -> Result<Part<Entry>, StoreError> {
    let limit = limit.clamp(1, MOST_ROWS);
    let mut all: Vec<Entry> =
        log::rows::<RequestLine>(c, q, after, limit + 1)?.into_iter().map(Entry::Request).collect();
    all.extend(log::refused(c, q, after, limit + 1)?.into_iter().map(Entry::Refused));
    all.sort_by_cached_key(|entry| {
        let place = entry.place();
        std::cmp::Reverse((place.at, place.tie))
    });
    Ok(Part::cut(all, limit, Entry::place))
}

/// Sums for exactly the filter.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Totals {
    /// Requests that have ended. Those that failed are among them.
    #[serde(flatten)]
    pub usage: Usage,
    /// Refused before they began, not charged, not among `requests`.
    pub refused: u64,
    /// Running now, not among `requests`.
    pub running: u64,
}

impl Totals {
    /// Everything somebody sent.
    pub const fn sent(&self) -> u64 {
        self.usage.requests + self.refused + self.running
    }

    /// Everything that brought nothing and cost nothing.
    pub const fn brought_nothing(&self) -> u64 {
        self.usage.failed + self.refused
    }
}

/// What a list would show without its state and its cause: the numbers on the way there.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Around {
    /// Everything somebody sent, running and refused ones included.
    pub sent: u64,
    /// What failed or was refused.
    pub failed: u64,
}

/// One bar of the chart.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Bar {
    pub at: Ms,
    /// All that ended or were refused.
    pub requests: u64,
    /// Those of them that failed or were refused.
    pub failed: u64,
    pub cost_idr_micro: Micros,
}

/// One day of the account's calendar.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DaySum {
    pub date: String,
    pub starts_at: Ms,
    #[serde(flatten)]
    pub usage: Usage,
    pub refused: u64,
}

/// The rows of one day, under the sums of that whole day.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DayGroup {
    pub day: DaySum,
    pub rows: Vec<Entry>,
}

/// The page.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Requests {
    pub span: Span,
    pub totals: Totals,
    /// The same for its period, key and model alone, whatever state or cause it asks for.
    pub around: Around,
    /// Every hour of the period, or every day when it is longer than a month, for exactly the filter.
    pub bars: Vec<Bar>,
    pub bars_are_hours: bool,
    /// Every day of the period, the oldest first; in a period of more than a month only those with requests.
    pub days: Vec<DaySum>,
    /// Requests that run now, for the strip above the list. They stand in the list too, at their place.
    pub running: Vec<RequestLine>,
    pub held_idr_micro: Micros,
    pub groups: Vec<DayGroup>,
    #[serde(serialize_with = "as_text")]
    pub next: Option<Cursor>,
    /// Why requests failed or were refused, for every key, the most frequent first.
    pub causes: Vec<Cause>,
}

pub(crate) fn as_text<S: serde::Serializer>(cursor: &Option<Cursor>, s: S) -> Result<S::Ok, S::Error> {
    match cursor {
        Some(cursor) => s.collect_str(cursor),
        None => s.serialize_none(),
    }
}

const MONTH: i64 = 31 * 24;
/// Causes that are read, one for each key: enough for every cause of a hundred keys.
const MOST_CAUSES: usize = 1_000;

/// One page of the list. `after` is the `next` of the page before.
pub fn requests(
    c: &Conn,
    who: &Customer,
    filter: &RequestFilter,
    after: Option<&Cursor>,
    limit: usize,
) -> Result<Requests, StoreError> {
    let query = filter.query(c, who)?;
    page(c, &who.zone, &query, after, limit)
}

pub(crate) fn page(
    c: &Conn,
    zone: &Zone,
    query: &Query,
    after: Option<&Cursor>,
    limit: usize,
) -> Result<Requests, StoreError> {
    let without = Query { state: None, cause: None, ..query.clone() };
    let around = log::hourly(c, &without)?;
    let is_part = query.state.is_some() || query.cause.is_some();
    let hours = if is_part { log::hourly_of(c, query, around.clone())? } else { around.clone() };
    let long = (query.span.to.get() - query.span.from.get()) / HOUR > MONTH;
    let days = day_sums(zone, query.span, &hours, long);
    let running = log::running::<RequestLine>(c, &without)?;
    let is_open = matches!(query.state, None | Some(StateFilter::Running)) && query.cause.is_none();
    let mut totals = Totals { running: if is_open { running.len() as u64 } else { 0 }, ..Totals::default() };
    for hour in hours.values() {
        log::sum_up(&mut totals.usage, &hour.usage);
        totals.refused += hour.refused;
    }
    let mut everything = Around { sent: running.len() as u64, failed: 0 };
    for hour in around.values() {
        everything.sent += hour.usage.requests + hour.refused;
        everything.failed += hour.usage.failed + hour.refused;
    }
    let part = entries(c, query, after, limit)?;
    Ok(Requests {
        span: query.span,
        totals,
        around: everything,
        bars: bars(zone, query.span, &hours, long),
        bars_are_hours: !long,
        held_idr_micro: running.iter().map(|line| line.request.held_idr_micro).sum(),
        running,
        groups: by_day(zone, query.span, &days, part.rows),
        days,
        next: part.next,
        causes: log::causes(c, query, MOST_CAUSES)?,
    })
}

/// The same list without refused groups, for the account API.
pub fn request_rows(
    c: &Conn,
    who: &Customer,
    filter: &RequestFilter,
    after: Option<&Cursor>,
    limit: usize,
) -> Result<Part<RequestRow>, StoreError> {
    let limit = limit.clamp(1, MOST_ROWS);
    let lines = log::rows::<RequestLine>(c, &filter.query(c, who)?, after, limit + 1)?;
    let part = Part::cut(lines, limit, RequestLine::place);
    Ok(Part { rows: part.rows.into_iter().map(|line| line.request).collect(), next: part.next })
}

/// Adds hours up to days. With `only_used`, days without anything are left out.
pub(crate) fn day_sums(zone: &Zone, span: Span, hours: &ByHour, only_used: bool) -> Vec<DaySum> {
    let days = Days::new(zone, span);
    let mut sums: Vec<DaySum> = days
        .starts()
        .iter()
        .map(|at| DaySum { date: date(zone, *at), starts_at: *at, usage: Usage::default(), refused: 0 })
        .collect();
    for (at, hour) in hours {
        if let Some(day) = days.position(*at).and_then(|n| sums.get_mut(n)) {
            log::sum_up(&mut day.usage, &hour.usage);
            day.refused += hour.refused;
        }
    }
    if only_used {
        sums.retain(|day| day.usage.requests + day.refused > 0);
    }
    sums
}

fn bars(zone: &Zone, span: Span, hours: &ByHour, by_day: bool) -> Vec<Bar> {
    if by_day {
        let bar = |day: DaySum| Bar {
            at: day.starts_at,
            requests: day.usage.requests + day.refused,
            failed: day.usage.failed + day.refused,
            cost_idr_micro: day.usage.cost_idr_micro,
        };
        return day_sums(zone, span, hours, false).into_iter().map(bar).collect();
    }
    let mut bars = Vec::new();
    let mut at = span.from;
    while at < span.to {
        let hour = hours.get(&at).copied().unwrap_or_default();
        bars.push(Bar {
            at,
            requests: hour.usage.requests + hour.refused,
            failed: hour.usage.failed + hour.refused,
            cost_idr_micro: hour.usage.cost_idr_micro,
        });
        at = Ms::new(at.get() + HOUR);
    }
    bars
}

fn by_day(zone: &Zone, span: Span, sums: &[DaySum], rows: Vec<Entry>) -> Vec<DayGroup> {
    let days = Days::new(zone, span);
    let mut groups: Vec<DayGroup> = Vec::new();
    for entry in rows {
        let Some(at) = days.position(entry.place().at).and_then(|n| days.starts().get(n)).copied() else { continue };
        if groups.last().is_none_or(|group| group.day.starts_at != at) {
            // A day whose only requests still run has no sums yet.
            let day = sums.iter().find(|day| day.starts_at == at).cloned().unwrap_or_else(|| DaySum {
                date: date(zone, at),
                starts_at: at,
                usage: Usage::default(),
                refused: 0,
            });
            groups.push(DayGroup { day, rows: Vec::new() });
        }
        if let Some(group) = groups.last_mut() {
            group.rows.push(entry);
        }
    }
    groups
}
