//! `/`: what needs somebody, money in, the month, the providers (PAR-121 to PAR-125).

mod line;
mod needs;
mod rows;

use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::Router;
use axum::routing::get;
use blance_accounts::Operator;
use blance_common::wib;
use blance_money::Micros;
use blance_store::{Conn, StoreError};
use blance_ui::{OpsCounts, Section};
use blance_views::ops::{self, Margin, Money, ProviderToday, Today};
use serde_json::{Value, json};

use crate::Ops;
use crate::desk::{Answer, Desk};
use crate::fault::Fault;
use crate::service::stops::setter;
use needs::Place;
pub(crate) use needs::{Need, warnings};

/// The numbers beside the navigation may be this old. An action of an operator makes them new at once.
const FRESH: Duration = Duration::from_secs(10);

pub(crate) fn routes() -> Router<Arc<Ops>> {
    Router::new().route("/", get(page))
}

/// The numbers of the last count. One for everybody, because everybody has the same tasks.
#[derive(Default)]
pub(crate) struct Counted(tokio::sync::Mutex<Option<(Instant, OpsCounts)>>);

impl Counted {
    /// After an action nobody should see the old numbers.
    pub async fn forget(&self) {
        *self.0.lock().await = None;
    }
}

fn count(needs: &[Need]) -> OpsCounts {
    let number = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
    let of = |place| number(needs.iter().filter(|need| need.place == place).count());
    OpsCounts { today: number(needs.len()), money: of(Place::Money), service: of(Place::Service) }
}

/// The numbers beside the entries of the navigation: all that waits, and what of it is done in each part. While one page
/// counts, the others wait for its answer instead of counting too.
pub(crate) async fn counts(desk: &Desk) -> Result<OpsCounts, Fault> {
    let mut kept = desk.ops.counted.0.lock().await;
    if let Some((at, counts)) = &*kept
        && at.elapsed() < FRESH
    {
        return Ok(counts.clone());
    }
    let counts = count(&waiting(desk).await?);
    *kept = Some((Instant::now(), counts.clone()));
    Ok(counts)
}

/// Everything that needs somebody now.
pub(crate) async fn waiting(desk: &Desk) -> Result<Vec<Need>, Fault> {
    needs::needs(desk, &needs::tasks(desk).await?).await
}

fn read(c: &Conn, op: &Operator) -> Result<(Today, [Money; 3], Margin), StoreError> {
    Ok((ops::today(c, op)?, ops::money(c, op)?, ops::margin(c, op, ops::Month::of(c.now()))?))
}

async fn page(desk: Desk) -> Answer {
    let (today, money, month) = desk.ask(read).await?;
    let needs = needs::needs(&desk, &today.tasks).await?;
    *desk.ops.counted.0.lock().await = Some((Instant::now(), count(&needs)));
    let catalogue = desk.ops.store().catalogue();
    let serving = ops::serving(&catalogue, today.now);
    let (level, words) = line::service(&serving, &today.tasks, &catalogue, |switch| setter(&desk, &switch.set_by));
    let data = json!({
        "service": {
            "level": level, "words": words, "per_minute": today.work.per_minute, "running": today.work.running,
            "held_idr_micro": today.work.held_idr_micro,
        },
        "came_in": {
            "sum_idr_micro": today.came_in.sum_idr_micro, "payments": today.came_in.payments,
            "new_customers": today.new_today, "hours": hours(&today.came_in.hours),
            "last": today.came_in.last.map(|(at, amount)| json!({"at": at, "sum_idr_micro": amount})),
        },
        "tasks": needs,
        "urgent": needs.iter().filter(|need| need.is_urgent()).count(),
        "checked_at": today.now,
        "numbers": numbers(&today, &money, &month),
        "customers": today.customers,
        "internal": today.internal,
        "month": {
            "name": blance_common::month_name(i8::try_from(wib::date(today.month.from).1).unwrap_or(1)),
            "spent_idr_micro": month.total.spent_idr_micro, "cost_idr_micro": month.total.cost_idr_micro,
            "fees_idr_micro": month.fees_idr_micro, "refunds_idr_micro": month.refunds_idr_micro,
            "kept_idr_micro": month.kept_idr_micro, "cost_guessed": true, "cost_is_missing": month.cost_is_missing,
        },
        "providers": today.providers.iter().map(provider).collect::<Vec<_>>(),
    });
    desk.page(Section::Today, "Today", "ops/today.html", data).await
}

/// The picture of the day takes all 24 hours; those that have not come are empty.
fn hours(until_now: &[Micros]) -> Vec<Micros> {
    let mut hours = until_now.to_vec();
    hours.resize(24, Micros::ZERO);
    hours
}

/// A line of numbers for today, seven days and the month so far (PAR-122 to PAR-124).
fn numbers(today: &Today, money: &[Money; 3], sums: &Margin) -> Vec<Value> {
    let rupiah = |name: &str, values: [Micros; 3]| json!({"name": name, "is": "rupiah", "values": values});
    let count = |name: &str, values: [u64; 3]| json!({"name": name, "is": "count", "values": values});
    let (day, week, month) = (&today.today, &today.week, &sums.total);
    let tokens = |row: &ops::MarginRow| row.input_tokens.saturating_add(row.output_tokens);
    vec![
        rupiah("Came in", [money[0].came_in_idr_micro, money[1].came_in_idr_micro, sums.paid_in_idr_micro]),
        count("New customers", [today.new_today, today.new_this_week, today.new_this_month]),
        count("Requests", [day.requests, week.requests, month.requests]),
        count("Refused before they began", today.refused),
        count("Tokens", [tokens(day), tokens(week), tokens(month)]),
        rupiah("Customers spent", [day.spent_idr_micro, week.spent_idr_micro, month.spent_idr_micro]),
        rupiah("Provider cost", [day.cost_idr_micro, week.cost_idr_micro, month.cost_idr_micro]),
        rupiah("Kept, before fees", [day.kept(), week.kept(), month.kept()]),
    ]
}

/// A provider as its row on Today shows it.
fn provider(p: &ProviderToday) -> Value {
    let state = crate::words::provider(p.state, p.approved);
    let level = if state.0 == "working" {
        "working"
    } else if state.2 == "is-stop" {
        "stopped"
    } else {
        "near"
    };
    let hours: Vec<f64> = p.first_token_day.iter().map(|(_, ms)| *ms as f64 / 1_000.0).collect();
    // Tenths of a percent, never 100 before it is reached.
    let answered = (p.requests_today > 0).then(|| {
        let tenths = (p.requests_today - p.failed_today.min(p.requests_today)) * 1_000 / p.requests_today;
        if tenths == 1_000 { "100%".to_owned() } else { format!("{},{}%", tenths / 10, tenths % 10) }
    });
    json!({
        "id": p.id, "name": p.name, "answered": answered, "first_token_ms": p.first_token_ms,
        "first_token_hours": hours, "cost_idr_micro": p.cost_idr_micro, "paid_idr_micro": p.spent_idr_micro,
        "level": level, "words": state.1,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_day_has_24_hours() {
        assert_eq!(hours(&[Micros::rupiah(5)]).len(), 24);
        assert_eq!(hours(&[Micros::ZERO; 24]).len(), 24);
    }
}
