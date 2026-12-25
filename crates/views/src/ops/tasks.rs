//! What needs an operator now, with everything for its one action (50-web.md 4, `/`).

use blance_accounts::Operator;
use blance_common::{Id, Ms, ProviderId, Usr};
use blance_money::{Micros, Price};
use blance_store::catalogue::{Catalogue, PriceRow, Provider};
use blance_store::jobs::{self, JobRun};
use blance_store::names::{ModelState, ProviderKeyState, ProviderState, Scope};
use blance_store::{Conn, StoreError, settings};
use rusqlite::OptionalExtension as _;
use serde::Serialize;

use super::health::{SwitchRow, all_switches};
use super::last_days;
use super::margin::{Month, short};
use super::orders::{OrderRow, to_decide, unknown_ones};
use super::serving::{Obstacle, Serving, Silence, serving};
use crate::days::{DAY, HOUR, MINUTE};
use crate::sql::count;

/// Something that needs an operator, with everything for its one action.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "snake_case", tag = "is")]
pub enum Task {
    /// Requests are stopped by an emergency stop.
    SwitchSet {
        switch: SwitchRow,
        /// Models on sale that nobody can use because of it.
        models: Vec<String>,
    },
    /// Nothing can be answered, because there is no provider that is on. `known`: one that only has to be switched on.
    NoProvider {
        known: Option<(i64, String)>,
    },
    /// Every model is off, or there is none.
    NothingOnSale {
        models: usize,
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
        /// None of its keys works, so it needs a new one first.
        needs_key: bool,
        /// Models on sale that nobody else answers for.
        models: Vec<String>,
    },
    /// Models on sale that nobody answers for, because this provider is off, has no key or may not be sold on yet.
    ProviderSilent {
        provider: i64,
        name: String,
        why: Obstacle,
        models: Vec<String>,
    },
    /// Half or more of its requests of the last fifteen minutes failed.
    ProviderFailing {
        provider: i64,
        name: String,
        failed: u64,
        requests: u64,
        /// The most frequent error.
        code: Option<String>,
    },
    /// A model that is on sale, and no provider is there for it.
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
    /// Models on sale of which nobody has written down what they cost us.
    CostUnknown {
        models: Vec<String>,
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
    /// Messages for Telegram that nobody has fetched for ten minutes: the bot does not run, or there is none.
    MessagesWait {
        waiting: u64,
        since: Ms,
    },
    /// The last one is too old, or the newest try has failed.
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

/// What needs somebody, without the sums that [`today`](super::today) shows beside it: for every page that only names the
/// number, and for the page of the thing itself.
pub fn waiting(c: &Conn, _: &Operator) -> Result<Vec<Task>, StoreError> {
    let day = last_days(c.now(), 1);
    let month = Month::of(c.now());
    let cost =
        |provider| Ok(short(c, crate::days::Span { from: month.from, to: day.to }, Some(provider))?.cost_idr_micro);
    tasks(c, cost, short(c, day, None)?.absorbed_idr_micro)
}

/// Everything that needs somebody. `cost_of` says what a provider has charged us this month, `absorbed` what could not be
/// charged to anybody today.
pub(super) fn tasks(
    c: &Conn,
    cost_of: impl Fn(ProviderId) -> Result<Micros, StoreError>,
    absorbed: Micros,
) -> Result<Vec<Task>, StoreError> {
    let (now, catalogue, settings) = (c.now(), c.catalogue(), c.settings());
    let serving = serving(&catalogue, now);
    let mut tasks: Vec<Task> = all_switches(c)?
        .into_iter()
        .filter(|s| s.in_force)
        .map(|switch| Task::SwitchSet { models: stopped_by(&serving, &switch), switch })
        .collect();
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
    for provider in catalogue.providers.iter().filter(|p| p.state == ProviderState::Tripped) {
        tasks.push(Task::ProviderTripped {
            provider: provider.id.0,
            name: provider.name.clone(),
            reason: provider.state_reason.clone().unwrap_or_default(),
            since: catalogue_state_at(c, provider.id.0)?,
            needs_key: !provider.keys.iter().any(|k| k.state == ProviderKeyState::On && k.secret.is_some()),
            models: silent_with(&serving, provider.id.0, Obstacle::Tripped),
        });
    }
    failing(c, &catalogue, &mut tasks)?;
    offered(&catalogue, &serving, &mut tasks);
    models(&catalogue, now, &mut tasks);
    for provider in &catalogue.providers {
        spend(provider, &cost_of, &mut tasks)?;
    }
    mail(c, &mut tasks)?;
    machine(c, now, &mut tasks)?;
    let level = settings.alert.absorbed_idr_day;
    if absorbed > Micros::rupiah(level) {
        tasks.push(Task::LossHigh { amount_idr_micro: absorbed, level_idr: level });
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

/// The models that are silent because of this stop.
fn stopped_by(serving: &Serving, switch: &SwitchRow) -> Vec<String> {
    let is_cause = |why: &Silence, model: &str| match (switch.scope, why) {
        (Scope::Model, Silence::Stopped) => switch.name == model,
        (Scope::Provider, Silence::Provider { id, why: Obstacle::Stopped, .. }) => switch.target == id.to_string(),
        _ => false,
    };
    serving.silent.iter().filter(|s| is_cause(&s.why, &s.model)).map(|s| s.model.clone()).collect()
}

fn silent_with(serving: &Serving, provider: i64, because: Obstacle) -> Vec<String> {
    let is_it = |why: &Silence| matches!(why, Silence::Provider { id, why, .. } if *id == provider && *why == because);
    serving.silent.iter().filter(|s| is_it(&s.why)).map(|s| s.model.clone()).collect()
}

/// What keeps customers from using anything at all, and models that wait for one provider. What a provider or a stop has
/// caused stands in the row of that provider or stop, so one fault is one task.
fn offered(catalogue: &Catalogue, serving: &Serving, tasks: &mut Vec<Task>) {
    let there = || catalogue.providers.iter().filter(|p| p.state != ProviderState::Deleted);
    let is_up = there().any(|p| matches!(p.state, ProviderState::On | ProviderState::Tripped));
    if serving.on_sale == 0 {
        // One step at a time: a model needs a provider first.
        tasks.push(if is_up {
            Task::NothingOnSale { models: catalogue.models.len() }
        } else {
            Task::NoProvider { known: there().next().map(|p| (p.id.0, p.name.clone())) }
        });
    }
    for provider in there() {
        for why in [Obstacle::NoKey, Obstacle::Off, Obstacle::NotApproved] {
            let models = silent_with(serving, provider.id.0, why);
            if !models.is_empty() {
                tasks.push(Task::ProviderSilent { provider: provider.id.0, name: provider.name.clone(), why, models });
            }
        }
    }
    let without = serving.silent.iter().filter(|s| s.why == Silence::NoWay);
    tasks.extend(without.map(|s| Task::NoRoute { model: s.model.clone() }));
}

fn failing(c: &Conn, catalogue: &Catalogue, tasks: &mut Vec<Task>) -> Result<(), StoreError> {
    let mut statement = c.prepare_cached(
        "SELECT provider_id, count(*), sum(state IN ('failed', 'cut')) FROM requests INDEXED BY requests_time
         WHERE started_at >= ?1 AND state <> 'running' GROUP BY provider_id",
    )?;
    let since = c.now().get() - 15 * MINUTE;
    let most = "SELECT error_code FROM requests INDEXED BY requests_time
                WHERE started_at >= ?1 AND provider_id = ?2 AND state IN ('failed', 'cut') AND error_code IS NOT NULL
                GROUP BY error_code ORDER BY count(*) DESC, 1 LIMIT 1";
    let mut rows = statement.query([since])?;
    while let Some(row) = rows.next()? {
        let (id, requests, failed): (i64, u64, u64) = (row.get(0)?, count(row, 1)?, count(row, 2)?);
        let Some(provider) = catalogue.provider(ProviderId(id)) else { continue };
        if provider.state == ProviderState::On && requests >= 5 && failed * 2 >= requests {
            let code = c.prepare_cached(most)?.query_row((since, id), |r| r.get(0)).optional()?;
            tasks.push(Task::ProviderFailing { provider: id, name: provider.name.clone(), failed, requests, code });
        }
    }
    Ok(())
}

/// Models on sale that cost more than they bring, or that end soon.
fn models(catalogue: &Catalogue, now: Ms, tasks: &mut Vec<Task>) {
    let (mut below_cost, mut ending, mut unknown) = (Vec::new(), Vec::new(), Vec::new());
    for model in catalogue.models.iter().filter(|model| model.state != ModelState::Off) {
        let serves = |provider: &&Provider| provider.state == ProviderState::On && provider.approval_ref.is_some();
        let has_cost = |price: &PriceRow| {
            price.cost.is_some() || model.routes.iter().any(|route| route.enabled && route.cost.is_some())
        };
        if model.price_at(now).is_some_and(|price| !has_cost(price)) {
            unknown.push(model.slug.clone());
        }
        let routes = model
            .routes
            .iter()
            .filter(|route| route.enabled)
            .filter(|route| catalogue.provider(route.provider).as_ref().is_some_and(serves));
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
    let unknown = (!unknown.is_empty()).then_some(Task::CostUnknown { models: unknown });
    tasks.extend(below_cost.into_iter().chain(unknown).chain(ending));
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
fn spend(
    provider: &Provider,
    cost_of: impl Fn(ProviderId) -> Result<Micros, StoreError>,
    tasks: &mut Vec<Task>,
) -> Result<(), StoreError> {
    let limit = provider.options["month_idr"].as_i64().filter(|limit| *limit > 0);
    let Some(limit) = limit.filter(|_| provider.state != ProviderState::Deleted) else { return Ok(()) };
    let cost = cost_of(provider.id)?;
    let percent = i128::from(cost.get()) / 10_000 / i128::from(limit);
    if percent >= 50 {
        tasks.push(Task::ProviderSpend {
            provider: provider.id.0,
            name: provider.name.clone(),
            percent: u8::try_from(percent).unwrap_or(u8::MAX),
            cost_idr_micro: cost,
            limit_idr: limit,
        });
    }
    Ok(())
}

/// Messages that are due since so long are late.
const LATE: i64 = 10 * MINUTE;

/// Mails and messages for Telegram leave on ways of their own, so each has its own fault and its own repair.
fn mail(c: &Conn, tasks: &mut Vec<Task>) -> Result<(), StoreError> {
    let waiting = |channel: &str| -> Result<(u64, Option<Ms>), StoreError> {
        let sql = "SELECT count(*), min(next_at) FROM outbox WHERE channel = ?1 AND state IN ('queued', 'sending')";
        Ok(c.prepare_cached(sql)?.query_row([channel], |r| Ok((count(r, 0)?, r.get(1)?)))?)
    };
    let is_late = |due: Option<Ms>| due.filter(|at| at.get() < c.now().get() - LATE);
    let (mails, due) = waiting("email")?;
    let sql = "SELECT count(*) FROM outbox INDEXED BY outbox_failed
               WHERE state = 'failed' AND created_at >= ?1 AND channel = 'email'";
    let failed = c.prepare_cached(sql)?.query_row([c.now().get() - DAY], |r| count(r, 0))?;
    let run = jobs::last(c, "mail")?;
    let error = run.as_ref().and_then(|run| run.error.clone());
    if error.is_some() || is_late(due).is_some() || failed > 0 {
        let since = run.and_then(|run| run.ok_at);
        tasks.push(Task::MailFailing { waiting: mails, failed, error, since });
    }
    let (ours, theirs) = (waiting("telegram_ops")?, waiting("telegram")?);
    if let Some(since) = [ours.1, theirs.1].into_iter().filter_map(is_late).min() {
        tasks.push(Task::MessagesWait { waiting: ours.0 + theirs.0, since });
    }
    Ok(())
}

/// What `blancectl` writes about the machine.
fn machine(c: &Conn, now: Ms, tasks: &mut Vec<Task>) -> Result<(), StoreError> {
    let old = |run: &Option<JobRun>, hours: i64| -> Option<(Option<Ms>, Option<String>)> {
        let last = run.as_ref().and_then(|run| run.ok_at);
        let error = run.as_ref().and_then(|run| run.error.clone());
        (error.is_some() || last.is_none_or(|at| at.get() < now.get() - hours * HOUR)).then_some((last, error))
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
