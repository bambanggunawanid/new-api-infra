//! Sums by day, model or key: `GET /api/v1/usage` and the charts.

use blance_accounts::Customer;
use blance_common::{Id, Key};
use blance_shapes::{Usage, UsageGroup, UsageReport};
use blance_store::{Conn, StoreError};
use rusqlite::params_from_iter;

use crate::Period;
use crate::log::{self, SUMS, usage as read_usage};
use crate::requests::{RequestFilter, day_sums, first_of_account};

/// By what a report is divided.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GroupBy {
    #[default]
    Day,
    Model,
    Key,
}

impl GroupBy {
    /// Reads `group_by=` of an address.
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "day" => Some(Self::Day),
            "model" => Some(Self::Model),
            "key" => Some(Self::Key),
            _ => None,
        }
    }
}

/// What requests used in a period, in days of the account's time zone. It reaches back to the first request, because the
/// hourly totals are kept for good. Days are complete and in order; models and keys come with the dearest first.
pub fn usage(
    c: &Conn,
    who: &Customer,
    period: Period,
    by: GroupBy,
    key: Option<Id<Key>>,
    model: Option<&str>,
) -> Result<UsageReport, StoreError> {
    let filter = RequestFilter { period, key, model: model.map(str::to_owned), ..RequestFilter::default() };
    let mut query = filter.query(c, who)?;
    query.span = period.span(&who.zone, c.now(), first_of_account(c, who)?);
    let groups = match by {
        GroupBy::Day => day_sums(&who.zone, query.span, &log::finished(c, &query)?, period == Period::All)
            .into_iter()
            .map(|day| UsageGroup { id: day.date.clone(), name: day.date, usage: day.usage })
            .collect(),
        GroupBy::Model | GroupBy::Key => {
            let (id, column) = match by {
                GroupBy::Key => ("(SELECT public_id || ' ' || name FROM api_keys WHERE id = h.key_id)", "h.key_id"),
                _ => ("(SELECT slug || ' ' || name FROM models WHERE id = h.model_id)", "h.model_id"),
            };
            let conditions = query.of_hours();
            let sql = format!(
                "SELECT {id}, {SUMS} FROM {} {} GROUP BY {column} ORDER BY sum(h.cost) DESC, 1",
                query.hours(),
                conditions.text()
            );
            let mut statement = c.prepare_cached(&sql)?;
            let rows = statement.query_map(params_from_iter(conditions.values()), |r| {
                let both: String = r.get(0)?;
                let (id, name) = both.split_once(' ').unwrap_or((&both, ""));
                Ok(UsageGroup { id: id.to_owned(), name: name.to_owned(), usage: read_usage(r, 1)? })
            })?;
            rows.collect::<Result<Vec<_>, _>>()?
        }
    };
    let mut total = Usage::default();
    for group in &groups {
        log::sum_up(&mut total, &group.usage);
    }
    Ok(UsageReport { from: query.span.from, to: query.span.to, time_zone: who.zone.name().to_owned(), total, groups })
}
