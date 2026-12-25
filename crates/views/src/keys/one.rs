use blance_accounts::Customer;
use blance_common::{Id, Key, KeyId, ModelId, Ms, UserId};
use blance_money::Micros;
use blance_store::{Conn, StoreError};
use rusqlite::{OptionalExtension as _, params_from_iter};
use serde::Serialize;

use super::{KeyRow, Story, load_one, row_of, story};
use crate::Cursor;
use crate::days::Span;
use crate::log::{self, Cause, Query};
use crate::pace::{Raise, Spending};
use crate::requests::{DaySum, Entry, day_sums, entries, first_moment};
use crate::sql::{count, sum};

/// What one model was used for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ModelShare {
    /// Its id, `claude-sonnet-5-6`.
    pub name: String,
    pub requests: u64,
    pub amount_idr_micro: Micros,
}

/// Spending of a customer or of one key by model, the largest first.
pub(crate) fn by_model(c: &Conn, user: UserId, key: Option<KeyId>, span: Span) -> Result<Vec<ModelShare>, StoreError> {
    let mut query = Query::new(Some(user), span);
    query.key = key;
    let conditions = query.of_hours();
    let sql = format!(
        "SELECT (SELECT slug FROM models WHERE id = h.model_id), sum(h.requests), sum(h.cost) FROM {} {}
         GROUP BY h.model_id ORDER BY 3 DESC, 1",
        query.hours(),
        conditions.text()
    );
    let mut statement = c.prepare_cached(&sql)?;
    let models = statement
        .query_map(params_from_iter(conditions.values()), |r| {
            Ok(ModelShare { name: r.get(0)?, requests: count(r, 1)?, amount_idr_micro: sum(r, 2)? })
        })?
        .collect::<Result<_, _>>()?;
    Ok(models)
}

/// [`by_model`] for the last days of a spending that is known already.
pub(crate) fn models_of(c: &Conn, spending: &Spending, last_days: usize) -> Vec<ModelShare> {
    let catalogue = c.catalogue();
    let share = |(model, days): (&ModelId, &Vec<(u64, Micros)>)| {
        let days = &days[days.len().saturating_sub(last_days)..];
        let requests = days.iter().map(|day| day.0).sum();
        (requests > 0).then(|| ModelShare {
            name: catalogue.model_by_id(*model).map_or_else(String::new, |model| model.slug.clone()),
            requests,
            amount_idr_micro: days.iter().map(|day| day.1).sum(),
        })
    };
    let mut models: Vec<ModelShare> = spending.by_model.iter().filter_map(share).collect();
    models.sort_by(|a, b| (b.amount_idr_micro, &a.name).cmp(&(a.amount_idr_micro, &b.name)));
    models
}

/// Everything about one key.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct KeyPage {
    #[serde(flatten)]
    pub row: KeyRow,
    /// Every day of the period, the oldest first.
    pub days: Vec<DaySum>,
    /// Spent in the period of the page, which is not the period of its cap.
    pub period_spent_idr_micro: Micros,
    pub models: Vec<ModelShare>,
    /// The newest requests and refused groups.
    pub latest: Vec<Entry>,
    /// Why requests failed or were refused in the period, the most frequent first.
    pub failures: Vec<Cause>,
    /// Amounts to raise the cap by.
    pub raise: Vec<Raise>,
    /// Only for a key that a request stopped at its cap.
    pub story: Option<Story>,
}

/// More than there are codes: every cause has its row, so the rows add up to the number above them.
const MOST_CAUSES: usize = 60;

/// One key: its days, its newest requests, its failures and what stopped it. `days` is 7 or 30.
pub fn key(c: &Conn, who: &Customer, id: Id<Key>, days: u32) -> Result<KeyPage, StoreError> {
    let number = row_of(c, who, id)?;
    let row = load_one(c, who.user, &who.zone, number)?;
    let first = first_moment(c, who)?;
    let span = crate::Period::Last(days).span(&who.zone, c.now(), Ms::new(0));
    let mut query = Query::new(Some(who.user), span);
    query.key = Some(number);
    let sums = day_sums(&who.zone, span, &log::hourly(c, &query)?, false);
    let ever = Query { span: Span { from: first, to: span.to }, ..query.clone() };
    Ok(KeyPage {
        period_spent_idr_micro: sums.iter().map(|day| day.usage.cost_idr_micro).sum(),
        days: sums,
        models: by_model(c, who.user, Some(number), span)?,
        latest: newest(c, &ever, 6)?,
        failures: log::causes(c, &query, MOST_CAUSES)?,
        raise: row.raises(),
        story: story(c, who.user, &who.zone, &row)?,
        row,
    })
}

/// The name of a key of this customer that is deleted. `None`: it is not, or it is none of theirs.
pub fn deleted_key(c: &Conn, who: &Customer, id: Id<Key>) -> Result<Option<String>, StoreError> {
    let sql = "SELECT name FROM api_keys WHERE public_id = ?1 AND user_id = ?2 AND state = 'deleted'";
    Ok(c.prepare_cached(sql)?.query_row((id, who.user), |r| r.get(0)).optional()?)
}

/// The newest entries. A refused group stands where its newest request does, because nobody pages from here.
pub(crate) fn newest(c: &Conn, query: &Query, limit: usize) -> Result<Vec<Entry>, StoreError> {
    let nothing: Option<&Cursor> = None;
    let mut rows = entries(c, query, nothing, limit + 60)?.rows;
    rows.sort_by_key(|entry| std::cmp::Reverse(entry.at()));
    rows.truncate(limit);
    Ok(rows)
}
