use blance_accounts::Operator;
use blance_common::{Ms, ProviderId, wib};
use blance_money::Micros;
use blance_store::{Conn, StoreError};
use rusqlite::{Row, params_from_iter};
use serde::Serialize;

use super::orders::paid;
use crate::days::Span;
use crate::sql::{Where, count, sum};

/// A month in Jakarta.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Month {
    pub from: Ms,
    /// The first moment of the next one.
    pub to: Ms,
}

impl Month {
    /// The month that contains a moment.
    pub fn of(at: Ms) -> Self {
        Self { from: wib::month_start(at), to: wib::next_month(at) }
    }

    /// The one before.
    pub fn before(self) -> Self {
        Self::of(Ms::new(self.from.get() - 1))
    }

    /// Reads `2026-12`.
    pub fn parse(text: &str) -> Option<Self> {
        crate::day(&super::jakarta(), &format!("{text}-01")).map(Self::of)
    }

    /// `2026-12`
    pub fn text(self) -> String {
        let (year, month, _) = wib::date(self.from);
        format!("{year:04}-{month:02}")
    }

    const fn span(self) -> Span {
        Span { from: self.from, to: self.to }
    }
}

/// What one model or provider earned, or all of them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct MarginRow {
    /// The id of the model, or the name of the provider.
    pub name: String,
    pub requests: u64,
    pub failed: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
    /// What customers paid for it, from their credit.
    pub spent_idr_micro: Micros,
    /// What the provider charges us.
    pub cost_idr_micro: Micros,
    /// Cost that could not be charged to anybody. It is part of `cost`.
    pub absorbed_idr_micro: Micros,
}

impl MarginRow {
    pub fn kept(&self) -> Micros {
        self.spent_idr_micro - self.cost_idr_micro
    }

    /// Customers paid, and yet no cost is known: the provider's prices are missing.
    pub fn cost_is_missing(&self) -> bool {
        self.spent_idr_micro.is_positive() && self.cost_idr_micro.is_zero()
    }

    /// Its name in the column `at`, and then [`SUMS`].
    fn read(r: &Row<'_>, at: usize) -> rusqlite::Result<Self> {
        Ok(Self {
            name: r.get::<_, Option<String>>(at)?.unwrap_or_default(),
            requests: count(r, at + 1)?,
            failed: count(r, at + 2)?,
            input_tokens: count(r, at + 3)?,
            output_tokens: count(r, at + 4)?,
            spent_idr_micro: sum(r, at + 5)?,
            cost_idr_micro: sum(r, at + 6)?,
            absorbed_idr_micro: sum(r, at + 7)?,
        })
    }
}

const SUMS: &str = "sum(h.requests), sum(h.failed), sum(h.tokens_in), sum(h.tokens_out), sum(h.cost), sum(h.provider_cost), \
     sum(h.absorbed)";

/// What a month brought (50-web.md 4, `/money/margin`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Margin {
    pub month: Month,
    /// The dearest first.
    pub models: Vec<MarginRow>,
    pub total: MarginRow,
    /// What payment providers kept, as far as they say so.
    pub fees_idr_micro: Micros,
    /// Payments taken back.
    pub refunds_idr_micro: Micros,
    /// Payments of the month. It is not the same as what was spent: credit lasts longer than a month.
    pub paid_in_idr_micro: Micros,
    /// Spent, less provider cost, fees and payments taken back. Every page takes it from here.
    pub kept_idr_micro: Micros,
    /// For some models no cost is known, so less was kept than it says.
    pub cost_is_missing: bool,
}

/// Spending, cost and what is kept, by model, for one month.
pub fn margin(c: &Conn, _: &Operator, month: Month) -> Result<Margin, StoreError> {
    let models = by(c, month.span(), "model_id", "(SELECT slug FROM models WHERE id = h.model_id)")?;
    let total = add_up(&models);
    let paid = paid(c, month.span())?;
    Ok(Margin {
        month,
        kept_idr_micro: total.kept() - paid.fees - paid.taken_back,
        cost_is_missing: models.iter().any(MarginRow::cost_is_missing),
        models,
        total,
        fees_idr_micro: paid.fees,
        refunds_idr_micro: paid.taken_back,
        paid_in_idr_micro: paid.came_in,
    })
}

/// A provider in a month: its bill by our own prices, by model.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ProviderMonth {
    pub month: Month,
    pub provider: i64,
    pub name: String,
    pub total: MarginRow,
    pub models: Vec<MarginRow>,
}

/// Every provider that did something in a month, the dearest first.
pub fn provider_month(c: &Conn, _: &Operator, month: Month) -> Result<Vec<ProviderMonth>, StoreError> {
    let sql = walk(
        &format!(
            "h.provider_id, (SELECT name FROM providers WHERE id = h.provider_id),
             (SELECT slug FROM models WHERE id = h.model_id), {SUMS}"
        ),
        "h.provider_id, h.model_id ORDER BY 1, 9 DESC",
    );
    let mut statement = c.prepare_cached(&sql)?;
    let mut rows = statement.query((month.from, month.to))?;
    let mut providers: Vec<ProviderMonth> = Vec::new();
    while let Some(row) = rows.next()? {
        let provider: i64 = row.get(0)?;
        if providers.last().is_none_or(|last| last.provider != provider) {
            let name: String = row.get(1)?;
            providers.push(ProviderMonth { month, provider, total: named(&name), name, models: Vec::new() });
        }
        if let Some(last) = providers.last_mut() {
            last.models.push(MarginRow::read(row, 2)?);
        }
    }
    for provider in &mut providers {
        let name = std::mem::take(&mut provider.total.name);
        provider.total = MarginRow { name, ..add_up(&provider.models) };
    }
    providers.sort_by_key(|p| std::cmp::Reverse(p.total.cost_idr_micro));
    Ok(providers)
}

/// The hourly totals lie in the order of the customers. For more than some hours it is faster to look into the drawer of
/// each customer than to follow the index by hour, which leads back and forth between them. So this walks through all
/// customers, on purpose.
fn walk(columns: &str, group: &str) -> String {
    format!(
        "SELECT {columns} FROM users u CROSS JOIN usage_hours h ON h.user_id = u.id
         WHERE h.hour >= ?1 AND h.hour < ?2 GROUP BY {group}"
    )
}

/// Sums of everybody by one column of `usage_hours`, the dearest first.
fn by(c: &Conn, span: Span, column: &str, name: &str) -> Result<Vec<MarginRow>, StoreError> {
    let sql = walk(&format!("{name}, {SUMS}"), &format!("h.{column} ORDER BY 6 DESC, 1"));
    let mut statement = c.prepare_cached(&sql)?;
    let rows = statement.query_map((span.from, span.to), |r| MarginRow::read(r, 0))?.collect::<Result<_, _>>()?;
    Ok(rows)
}

/// Sums of everybody by provider, for two periods that end now: one walk for both. The names are row numbers.
pub(super) fn by_provider(c: &Conn, first: Span, second: Span) -> Result<[Vec<MarginRow>; 2], StoreError> {
    let sql = walk(
        &format!("CAST(h.provider_id AS TEXT), {SUMS}, h.hour >= ?3, h.hour >= ?4"),
        "h.provider_id, h.hour >= ?3, h.hour >= ?4",
    );
    let mut statement = c.prepare_cached(&sql)?;
    let mut rows = statement.query((first.from.min(second.from), first.to, first.from, second.from))?;
    let mut sums = [Vec::<MarginRow>::new(), Vec::new()];
    while let Some(row) = rows.next()? {
        let part = MarginRow::read(row, 0)?;
        for (n, sums) in sums.iter_mut().enumerate() {
            if row.get::<_, bool>(8 + n)? {
                match sums.iter_mut().find(|sum| sum.name == part.name) {
                    Some(sum) => {
                        *sum = MarginRow { name: part.name.clone(), ..add_up(&[sum.clone(), part.clone()]) };
                    }
                    None => sums.push(part.clone()),
                }
            }
        }
    }
    Ok(sums)
}

/// Sums of everybody, or of one provider, in a short time: some days at most.
pub(super) fn short(c: &Conn, span: Span, provider: Option<ProviderId>) -> Result<MarginRow, StoreError> {
    let mut conditions = Where::default();
    conditions.and("h.hour >= ?", span.from).and("h.hour < ?", span.to).maybe("h.provider_id = ?", provider);
    let sql = format!("SELECT '', {SUMS} FROM usage_hours h INDEXED BY usage_hours_hour {}", conditions.text());
    Ok(c.prepare_cached(&sql)?.query_row(params_from_iter(conditions.values()), |r| MarginRow::read(r, 0))?)
}

fn named(name: &str) -> MarginRow {
    MarginRow { name: name.to_owned(), ..add_up(&[]) }
}

pub(super) fn add_up(rows: &[MarginRow]) -> MarginRow {
    let mut total = MarginRow {
        name: String::new(),
        requests: 0,
        failed: 0,
        input_tokens: 0,
        output_tokens: 0,
        spent_idr_micro: Micros::ZERO,
        cost_idr_micro: Micros::ZERO,
        absorbed_idr_micro: Micros::ZERO,
    };
    for row in rows {
        total.requests += row.requests;
        total.failed += row.failed;
        total.input_tokens += row.input_tokens;
        total.output_tokens += row.output_tokens;
        total.spent_idr_micro += row.spent_idr_micro;
        total.cost_idr_micro += row.cost_idr_micro;
        total.absorbed_idr_micro += row.absorbed_idr_micro;
    }
    total
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_month_is_that_of_jakarta() {
        let december = Month::parse("2026-12").unwrap();
        assert_eq!(december.from.rfc3339(), "2026-11-30T17:00:00.000Z");
        assert_eq!(december.to.rfc3339(), "2026-12-31T17:00:00.000Z");
        assert_eq!((december.text().as_str(), december.before().text().as_str()), ("2026-12", "2026-11"));
        assert_eq!(Month::of(Ms::new(december.to.get() - 1)), december);
        assert!(Month::parse("2026-13").is_none() && Month::parse("december").is_none());
    }
}
