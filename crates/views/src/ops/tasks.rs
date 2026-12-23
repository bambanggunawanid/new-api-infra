//! What needs an operator now, with everything for its one action (50-web.md 4, `/`).

use blance_common::{Id, Ms, ProviderId, Usr};
use blance_money::{Micros, Price};
use blance_store::catalogue::{Catalogue, Provider};
use blance_store::jobs::{self, JobRun};
use blance_store::names::{ModelState, ProviderState};
use blance_store::{Conn, StoreError, settings};
use serde::Serialize;

use super::health::{SwitchRow, all_switches, outbox};
use super::margin::MarginRow;
use super::orders::{OrderRow, to_decide, unknown_ones};
use super::today::ProviderToday;
use crate::days::{DAY, HOUR, MINUTE};
use crate::sql::count;

/// Something that needs an operator, with everything for its one action.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "snake_case", tag = "is")]
pub enum Task {
    /// Requests are stopped by an emergency stop.
    SwitchSet {
        switch: SwitchRow,
    },
    /// The nightly check found something, or did not run.
    LedgerFailed {
        error: String,
        since: Option<Ms>,
    },
    /// Money arrived that does not fit its payment: decide.
    OrderReview {
        order: Box<OrderRow>,
    },
    OrderAlert {
        order: Box<OrderRow>,
    },
    /// Money arrived for orders that this database does not know.
    UnknownPayments {
        times: usize,
        amount_idr: i64,
        since: Ms,
    },
    /// Providers were not asked about payments for more than ten minutes.
    PaymentsSilent {
        since: Option<Ms>,
        error: Option<String>,
    },
    ProviderTripped {
        provider: i64,
        name: String,
        reason: String,
        since: Option<Ms>,
    },
    /// Half or more of its requests of the last fifteen minutes failed.
    ProviderFailing {
        provider: i64,
        name: String,
        failed: u64,
        requests: u64,
    },
    /// A model that is on sale, and nobody can answer.
    NoRoute {
        model: String,
    },
    /// We pay more than we get.
    PriceBelowCost {
        model: String,
        what: &'static str,
        price: i64,
        cost: i64,
    },
    ModelRetires {
        model: String,
        at: Ms,
    },
    /// Half, three quarters or nine tenths of what we allow ourselves at a provider in a month.
    ProviderSpend {
        provider: i64,
        name: String,
        percent: u8,
        cost_idr_micro: Micros,
        limit_idr: i64,
    },
    MailFailing {
        waiting: u64,
        failed: u64,
        error: Option<String>,
        since: Option<Ms>,
    },
    BackupOld {
        last_at: Option<Ms>,
        error: Option<String>,
    },
    DrillOld {
        last_at: Option<Ms>,
        error: Option<String>,
    },
    DiskFull {
        percent: u8,
    },
    /// More cost than usual could not be charged to anybody today.
    LossHigh {
        amount_idr_micro: Micros,
        level_idr: i64,
    },
    /// The paper copy of the master key was never compared.
    CopyNotConfirmed,
    /// Name, address, registration or privacy contact are missing: nobody can sign up.
    OperatorUnknown,
    PrivacyDue {
        customer: Id<Usr>,
        name: String,
        kind: String,
        due_at: Ms,
    },
}

/// Everything that needs somebody, the most urgent first. `today` are the sums of the day.
pub(super) fn tasks(c: &Conn, providers: &[ProviderToday], today: &MarginRow) -> Result<Vec<Task>, StoreError> {
    let (now, catalogue, settings) = (c.now(), c.catalogue(), c.settings());
    let mut tasks: Vec<Task> =
        all_switches(c)?.into_iter().filter(|s| s.in_force).map(|switch| Task::SwitchSet { switch }).collect();
    if let Some(run) = jobs::last(c, "ledger_check")?
        && let Some(error) = run.error
    {
        tasks.push(Task::LedgerFailed { error, since: run.finished_at });
    }
    let (review, alerts) = to_decide(c)?;
    tasks.extend(review.into_iter().map(|order| Task::OrderReview { order: Box::new(order) }));
    tasks.extend(alerts.into_iter().map(|order| Task::OrderAlert { order: Box::new(order) }));
    let unknown = unknown_ones(c)?;
    if let Some(since) = unknown.iter().map(|payment| payment.at).min() {
        let amount_idr = unknown.iter().filter_map(|payment| payment.amount_idr).sum();
        tasks.push(Task::UnknownPayments { times: unknown.len(), amount_idr, since });
    }
    payments_silent(c, &mut tasks)?;
    for provider in providers.iter().filter(|p| p.state == ProviderState::Tripped) {
        let since = catalogue_state_at(c, provider.id)?;
        let reason = provider.state_reason.clone().unwrap_or_default();
        tasks.push(Task::ProviderTripped { provider: provider.id, name: provider.name.clone(), reason, since });
    }
    failing(c, providers, &mut tasks)?;
    models(&catalogue, now, &mut tasks);
    for provider in providers {
        spend(&catalogue, provider, &mut tasks);
    }
    mail(c, &mut tasks)?;
    machine(c, now, &mut tasks)?;
    let level = settings.alert.absorbed_idr_day;
    if today.absorbed_idr_micro > Micros::rupiah(level) {
        tasks.push(Task::LossHigh { amount_idr_micro: today.absorbed_idr_micro, level_idr: level });
    }
    if settings::recall(c, "vault.copy_confirmed")?.is_none() {
        tasks.push(Task::CopyNotConfirmed);
    }
    if !settings.operator.is_complete() {
        tasks.push(Task::OperatorUnknown);
    }
    let mut statement = c.prepare_cached(
        "SELECT u.public_id, u.username, p.kind, p.due_at FROM privacy_requests p JOIN users u ON u.id = p.user_id
         WHERE p.state = 'open' ORDER BY p.due_at LIMIT 20",
    )?;
    let mut due = statement.query(())?;
    while let Some(row) = due.next()? {
        let (customer, name, kind, due_at) = (row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?);
        tasks.push(Task::PrivacyDue { customer, name, kind, due_at });
    }
    Ok(tasks)
}

/// The job asks once a minute, but only while somebody waits for a payment does silence matter.
fn payments_silent(c: &Conn, tasks: &mut Vec<Task>) -> Result<(), StoreError> {
    let sql = "SELECT EXISTS (SELECT 1 FROM orders WHERE state IN ('created', 'pending') AND created_at < ?1)";
    let limit = c.now().get() - 10 * MINUTE;
    if !c.prepare_cached(sql)?.query_row([limit], |r| r.get::<_, bool>(0))? {
        return Ok(());
    }
    let run = jobs::last(c, "payments")?;
    let last = run.as_ref().and_then(|run| run.ok_at);
    if last.is_none_or(|at| at.get() < limit) {
        tasks.push(Task::PaymentsSilent { since: last, error: run.and_then(|run| run.error) });
    }
    Ok(())
}

fn catalogue_state_at(c: &Conn, provider: i64) -> Result<Option<Ms>, StoreError> {
    Ok(c.prepare_cached("SELECT state_at FROM providers WHERE id = ?1")?.query_row([provider], |r| r.get(0))?)
}

fn failing(c: &Conn, providers: &[ProviderToday], tasks: &mut Vec<Task>) -> Result<(), StoreError> {
    let mut statement = c.prepare_cached(
        "SELECT provider_id, count(*), sum(state IN ('failed', 'cut')) FROM requests INDEXED BY requests_time
         WHERE started_at >= ?1 AND state <> 'running' GROUP BY provider_id",
    )?;
    let mut rows = statement.query([c.now().get() - 15 * MINUTE])?;
    while let Some(row) = rows.next()? {
        let (id, requests, failed): (i64, u64, u64) = (row.get(0)?, count(row, 1)?, count(row, 2)?);
        let Some(provider) = providers.iter().find(|p| p.id == id) else { continue };
        if provider.state == ProviderState::On && requests >= 5 && failed * 2 >= requests {
            tasks.push(Task::ProviderFailing { provider: id, name: provider.name.clone(), failed, requests });
        }
    }
    Ok(())
}

/// Models on sale that nobody serves, that cost more than they bring, or that end soon.
fn models(catalogue: &Catalogue, now: Ms, tasks: &mut Vec<Task>) {
    let (mut without, mut below_cost, mut ending) = (Vec::new(), Vec::new(), Vec::new());
    for model in catalogue.models.iter().filter(|model| model.state != ModelState::Off) {
        let serves = |provider: &&Provider| provider.state == ProviderState::On && provider.approval_ref.is_some();
        let mut routes = model
            .routes
            .iter()
            .filter(|route| route.enabled)
            .filter(|route| catalogue.provider(route.provider).as_ref().is_some_and(serves))
            .peekable();
        if routes.peek().is_none() {
            without.push(Task::NoRoute { model: model.slug.clone() });
        }
        if let Some(price) = model.price_at(now)
            && let Some((what, of, cost)) = routes
                .filter_map(|route| route.cost.as_ref().or(price.cost.as_ref()))
                .find_map(|cost| below(&price.price, cost))
        {
            below_cost.push(Task::PriceBelowCost { model: model.slug.clone(), what, price: of, cost });
        }
        if let Some(at) = model.retires_at.filter(|at| at.get() < now.get() + 30 * DAY) {
            ending.push(Task::ModelRetires { model: model.slug.clone(), at });
        }
    }
    tasks.extend(without.into_iter().chain(below_cost).chain(ending));
}

/// The first part of a price that is below what it costs us: which, the price and the cost.
fn below(price: &Price, cost: &Price) -> Option<(&'static str, i64, i64)> {
    match (price, cost) {
        (Price::Request { each }, Price::Request { each: cost }) => {
            (each < cost).then(|| ("request", each.whole_rupiah(), cost.whole_rupiah()))
        }
        (Price::Tokens { base, long }, Price::Tokens { base: cost, long: long_cost }) => {
            let parts = |a: &blance_money::Rates, b: &blance_money::Rates| {
                [
                    ("input", a.input, b.input),
                    ("output", a.output, b.output),
                    ("cache_write_5m", a.write_5m, b.write_5m),
                    ("cache_write_1h", a.write_1h, b.write_1h),
                    ("cache_read", a.read, b.read),
                ]
                .into_iter()
                .find(|(_, price, cost)| price < cost)
            };
            parts(base, cost).or_else(|| match (long, long_cost) {
                (Some(long), Some(cost)) => parts(&long.rates, &cost.rates),
                (None, Some(cost)) => parts(base, &cost.rates),
                _ => None,
            })
        }
        _ => None,
    }
}

/// `options.month_idr` of a provider is what we allow ourselves there in a month, whole rupiah.
fn spend(catalogue: &Catalogue, provider: &ProviderToday, tasks: &mut Vec<Task>) {
    let limit = catalogue.provider(ProviderId(provider.id)).and_then(|p| p.options["month_idr"].as_i64());
    let Some(limit) = limit.filter(|limit| *limit > 0) else { return };
    let percent = i128::from(provider.cost_idr_micro.get()) / 10_000 / i128::from(limit);
    if percent >= 50 {
        tasks.push(Task::ProviderSpend {
            provider: provider.id,
            name: provider.name.clone(),
            percent: u8::try_from(percent).unwrap_or(u8::MAX),
            cost_idr_micro: provider.cost_idr_micro,
            limit_idr: limit,
        });
    }
}

fn mail(c: &Conn, tasks: &mut Vec<Task>) -> Result<(), StoreError> {
    let outbox = outbox(c)?;
    let run = jobs::last(c, "mail")?;
    let error = run.as_ref().and_then(|run| run.error.clone());
    let is_late = outbox.oldest_due.is_some_and(|at| at.get() < c.now().get() - 10 * MINUTE);
    if error.is_some() || is_late || outbox.failed > 0 {
        let since = run.and_then(|run| run.ok_at);
        tasks.push(Task::MailFailing { waiting: outbox.waiting, failed: outbox.failed, error, since });
    }
    Ok(())
}

/// What `blancectl` writes about the machine.
fn machine(c: &Conn, now: Ms, tasks: &mut Vec<Task>) -> Result<(), StoreError> {
    let old = |run: &Option<JobRun>, hours: i64| -> Option<(Option<Ms>, Option<String>)> {
        let last = run.as_ref().and_then(|run| run.ok_at);
        last.is_none_or(|at| at.get() < now.get() - hours * HOUR)
            .then(|| (last, run.as_ref().and_then(|run| run.error.clone())))
    };
    if let Some((last_at, error)) = old(&jobs::last(c, "backup")?, 26) {
        tasks.push(Task::BackupOld { last_at, error });
    }
    if let Some((last_at, error)) = old(&jobs::last(c, "drill")?, 8 * 24) {
        tasks.push(Task::DrillOld { last_at, error });
    }
    if let Some(run) = jobs::last(c, "disk")? {
        let (total, free) = (run.data["total"].as_u64().unwrap_or(0), run.data["free"].as_u64().unwrap_or(0));
        let used = total.saturating_sub(free).saturating_mul(100).checked_div(total).unwrap_or(0);
        if used >= 80 {
            tasks.push(Task::DiskFull { percent: u8::try_from(used).unwrap_or(100) });
        }
    }
    Ok(())
}
