//! The job that asks about open payments: a callback can be lost, a server can stop at the wrong moment.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

use blance_common::{Ms, OrderId};
use blance_shapes::{Notice, OrderState};
use blance_store::names::PayProvider;
use blance_store::outbox::{self, To};
use blance_store::{Conn, StoreError, Tx, jobs};
use futures_util::StreamExt as _;
use rusqlite::params;

use crate::apply::{UNANSWERED, to_review};
use crate::ask::{Outcome, Patience};
use crate::limits::lock;
use crate::order::{Order, Review};
use crate::state::By;
use crate::{Pay, PayError};

/// The name of the job in `job_runs`.
pub(crate) const JOB: &str = "payments";
/// Orders of one provider in one round (PAR-233). Each has its own places, so that one which is silent or not connected
/// takes none from the others.
const MOST: u32 = 50;
/// Questions at the same time.
const AT_ONCE: usize = 4;
/// After so many questions without an answer in a row the provider is left alone until the next round.
const GIVE_UP: u32 = 5;
/// A signed message is dealt with within minutes. After so long without an answer somebody has to look.
const TOO_LONG: Duration = Duration::from_secs(6 * 3_600);
/// Until then the job goes on asking.
const HOPELESS: Duration = Duration::from_secs(30 * 24 * 3_600);
/// How long the job may be silent before the operators are told.
const SILENCE: Duration = Duration::from_secs(600);

/// What a round did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PollReport {
    pub asked: u32,
    pub credited: u32,
    pub review: u32,
    pub expired: u32,
    pub failed: u32,
    /// Questions without a useful answer.
    pub unanswered: u32,
    /// Those of them where the provider itself did not work. The others were a clear "no", for example about a payment
    /// that never reached the provider.
    pub outages: u32,
    /// The database did not work, or no provider answered any question.
    pub error: Option<String>,
}

impl PollReport {
    /// The result of the job: an error is shown on the operators' health page.
    pub fn verdict(&self) -> Result<(), String> {
        self.error.clone().map_or(Ok(()), Err)
    }

    /// Adds what came of asking. One order that fails does not keep the others waiting, but the round is not good.
    pub(crate) fn add(&mut self, answers: &Answers) {
        for (_, answer) in answers {
            match answer {
                Ok(outcome) => self.count(*outcome),
                Err(error) => self.failed(error),
            }
        }
    }

    fn count(&mut self, outcome: Outcome) {
        match outcome {
            Outcome::Busy | Outcome::NotConnected | Outcome::NoReference => return,
            Outcome::Credited => self.credited += 1,
            Outcome::Review => self.review += 1,
            Outcome::Expired => self.expired += 1,
            Outcome::Failed => self.failed += 1,
            Outcome::NoAnswer { outage } => {
                self.unanswered += 1;
                self.outages += u32::from(outage);
            }
            _ => {}
        }
        self.asked += 1;
    }

    /// The first error is told; the others are in the log.
    fn failed(&mut self, error: &PayError) {
        self.error.get_or_insert_with(|| error.to_string());
    }
}

/// What came of asking about several orders.
pub(crate) type Answers = Vec<(OrderId, Result<Outcome, PayError>)>;

impl Pay {
    /// One round: asks about every order whose time has come, then ends what has run out.
    pub async fn poll_due(&self) -> PollReport {
        let mut report = PollReport::default();
        self.round(&mut report).await;
        if report.error.is_none() && report.outages > 0 && report.outages == report.asked {
            report.error = Some(format!("No provider answered any of {} questions.", report.asked));
        }
        if report != PollReport::default() {
            tracing::info!(?report, "payments were checked");
        }
        report
    }

    /// Every part runs whatever happens in the others: an answer that cannot be applied must not keep unpaid orders open.
    async fn round(&self, report: &mut PollReport) {
        let silent = Silent::default();
        let providers: Vec<PayProvider> = self.adapters.iter().map(|adapter| adapter.name()).collect();
        let due = self.found(report, move |c| due(c, &providers)).await;
        report.add(&self.ask_all(&due, &silent).await);

        // PAR-234: five minutes after the deadline, after one last question.
        let overdue = self.found(report, overdue).await;
        let last: Vec<_> = overdue.iter().filter(|(_, _, is_asked)| !is_asked).map(|(id, p, _)| (*id, *p)).collect();
        report.add(&self.ask_all(&last, &silent).await);
        for (id, ..) in overdue {
            match self.write_surely(id, move |tx| end(tx, id)).await {
                Ok(Outcome::Expired) => report.expired += 1,
                Ok(Outcome::Review) => report.review += 1,
                Ok(_) => {}
                Err(error) => report.failed(&error),
            }
        }
        for id in self.found(report, never_started).await {
            match self.write_surely(id, move |tx| give_up(tx, id)).await {
                Ok(is_over) => report.failed += u32::from(is_over),
                Err(error) => report.failed(&error),
            }
        }
        for id in self.found(report, not_answered).await {
            if let Err(error) = self.write_surely(id, move |tx| tell_unanswered(tx, id)).await {
                report.failed(&error);
            }
        }
    }

    /// Reads a list of orders; an error is noted and leaves it empty.
    async fn found<T: Send + 'static>(
        &self,
        report: &mut PollReport,
        read: impl FnOnce(&Conn) -> Result<Vec<T>, PayError> + Send + 'static,
    ) -> Vec<T> {
        self.store.read(read).await.unwrap_or_else(|error| {
            report.failed(&error);
            Vec::new()
        })
    }

    /// Asks about these orders, a few at once.
    pub(crate) async fn ask_all(&self, orders: &[(OrderId, PayProvider)], silent: &Silent) -> Answers {
        let ask = |(id, provider): (OrderId, PayProvider)| async move {
            if silent.is(provider) {
                return (id, Ok(Outcome::Busy));
            }
            let answer = self.refresh(id, "system", Patience::None, None).await;
            if let Ok(outcome) = &answer {
                silent.note(provider, *outcome);
            }
            (id, answer)
        };
        futures_util::stream::iter(orders.iter().copied().map(ask)).buffer_unordered(AT_ONCE).collect().await
    }

    /// Tells the operators when payments wait and nobody has asked about them for ten minutes.
    pub(crate) async fn watch_silence(&self) -> Result<(), StoreError> {
        let since = self.store.read(silent_since).await?;
        let Some(since) = since else { return Ok(()) };
        let silent = self.store.now().since(since);
        if silent < SILENCE {
            return Ok(());
        }
        let minutes = u32::try_from(silent.as_secs() / 60).unwrap_or(u32::MAX);
        let told = move |tx: &Tx| {
            // Once for each silence, not once a minute.
            outbox::push(tx, To::Operators, &Notice::PaymentsSilent { minutes }, &format!("silent:{}", since.get()))
        };
        self.store.write(told).await?;
        Ok(())
    }
}

/// Providers that have stopped answering in this round.
#[derive(Default)]
pub(crate) struct Silent(Mutex<HashMap<PayProvider, u32>>);

impl Silent {
    fn is(&self, provider: PayProvider) -> bool {
        lock(&self.0).get(&provider).is_some_and(|times| *times >= GIVE_UP)
    }

    fn note(&self, provider: PayProvider, outcome: Outcome) {
        let mut times = lock(&self.0);
        match outcome {
            Outcome::NoAnswer { outage: true } => *times.entry(provider).or_default() += 1,
            Outcome::Busy | Outcome::NotConnected | Outcome::NoReference => {}
            _ => {
                times.remove(&provider);
            }
        }
    }
}

/// PAR-233: open orders older than two minutes, every minute in their first quarter of an hour, every five minutes until
/// half an hour after their end, then every hour; ended ones every hour for a day after their end.
///
/// Every order whose signed message waits for an answer as well, whatever its state and age: that message may be the only
/// trace of the money. Only providers that can be asked, each with its own places.
fn due(c: &Conn, providers: &[PayProvider]) -> Result<Vec<(OrderId, PayProvider)>, PayError> {
    let ago = |minutes: u64| c.now().minus(Duration::from_secs(minutes * 60));
    // The first condition is for speed: three short stretches of indexes instead of every order there ever was. An order
    // lives two days at most, so what was changed four days ago or earlier ended more than a day ago.
    let sql = "SELECT id, provider FROM orders WHERE rowid IN (
                 SELECT rowid FROM orders WHERE told_at > ?10
                 UNION ALL SELECT rowid FROM orders WHERE state IN ('created', 'pending')
                 UNION ALL SELECT rowid FROM orders WHERE state IN ('expired', 'cancelled', 'failed') AND updated_at > ?12)
               AND provider = ?9 AND (
                 (told_at > ?10 AND (provider_ref IS NOT NULL OR told_ref IS NOT NULL OR provider = 'duitku') AND
                  coalesce(checked_at, 0) <= CASE WHEN told_at > ?2 THEN ?3 WHEN told_at > ?11 THEN ?5 ELSE ?6 END)
                 OR ((provider_ref IS NOT NULL OR provider = 'duitku') AND (
                  (state IN ('created', 'pending') AND created_at <= ?1 AND
                   coalesce(checked_at, 0) <= CASE WHEN created_at > ?2 THEN ?3 WHEN expires_at > ?4 THEN ?5 ELSE ?6 END)
                  OR (state IN ('expired', 'cancelled', 'failed') AND expires_at > ?7 AND coalesce(checked_at, 0) <= ?6))))
               ORDER BY coalesce(checked_at, 0), id LIMIT ?8";
    let hopeless = c.now().minus(HOPELESS);
    let mut statement = c.prepare_cached(sql)?;
    let mut all = Vec::new();
    for provider in providers {
        let times = params![
            ago(2),
            ago(15),
            ago(1),
            ago(30),
            ago(5),
            ago(60),
            ago(24 * 60),
            MOST,
            provider,
            hopeless,
            ago(120),
            ago(4 * 24 * 60),
        ];
        for row in statement.query_map(times, |r| Ok((r.get(0)?, r.get(1)?)))? {
            all.push(row?);
        }
    }
    Ok(all)
}

/// Orders whose time is over, and whether the provider was asked after it ended.
fn overdue(c: &Conn) -> Result<Vec<(OrderId, PayProvider, bool)>, PayError> {
    let sql = "SELECT id, provider, coalesce(checked_at, 0) >= expires_at FROM orders
               WHERE state IN ('created', 'pending') AND expires_at <= ?1 ORDER BY expires_at, id LIMIT ?2";
    let mut statement = c.prepare_cached(sql)?;
    let rows = statement
        .query_map((c.now().minus(Duration::from_secs(300)), MOST), |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Ends an order whose time is over. A part that arrived is not forgotten: an operator decides (PAR-227).
fn end(tx: &Tx, id: OrderId) -> Result<Outcome, PayError> {
    let mut order = Order::need(tx, id)?;
    if !order.is_open() || order.expires_at > tx.now() {
        return Ok(Outcome::Unchanged);
    }
    if order.had_arrived() {
        return to_review(tx, order, Review::Underpaid, "system", "The rest did not come in time.");
    }
    order.go(tx, OrderState::Expired, By::Itself, "system", "Not paid in time.")?;
    Ok(Outcome::Expired)
}

/// Orders whose signed message is without an answer for hours, and nobody was told.
fn not_answered(c: &Conn) -> Result<Vec<OrderId>, PayError> {
    let sql = "SELECT id FROM orders WHERE told_at <= ?1 AND NOT EXISTS (
                 SELECT 1 FROM order_events e WHERE e.order_id = orders.id AND e.at >= told_at + ?2 AND e.to_state IS NULL
                   AND substr(e.note, 1, length(?4)) = ?4) LIMIT ?3";
    let hours = i64::try_from(TOO_LONG.as_millis()).unwrap_or(i64::MAX);
    let mut statement = c.prepare_cached(sql)?;
    let rows = statement.query_map((c.now().minus(TOO_LONG), hours, MOST, UNANSWERED), |r| r.get(0))?;
    Ok(rows.collect::<Result<_, _>>()?)
}

fn tell_unanswered(tx: &Tx, id: OrderId) -> Result<(), PayError> {
    let mut order = Order::need(tx, id)?;
    if let Some(at) = order.told_at {
        let what =
            format!("{UNANSWERED} at {}, but does not answer our questions. Look at it in its portal.", at.rfc3339());
        order.raise(tx, "system", &what)?;
    }
    Ok(())
}

/// PAR-214: the server stopped between writing the order and the provider's answer. The customer never saw a page.
fn never_started(c: &Conn) -> Result<Vec<OrderId>, PayError> {
    let sql = "SELECT id FROM orders WHERE state = 'created' AND provider_ref IS NULL AND created_at <= ?1 LIMIT ?2";
    let mut statement = c.prepare_cached(sql)?;
    let rows = statement.query_map((c.now().minus(Duration::from_secs(600)), MOST), |r| r.get(0))?;
    Ok(rows.collect::<Result<_, _>>()?)
}

fn give_up(tx: &Tx, id: OrderId) -> Result<bool, PayError> {
    let mut order = Order::need(tx, id)?;
    if order.state != OrderState::Created || order.provider_ref.is_some() {
        return Ok(false);
    }
    order.go(tx, OrderState::Failed, By::Itself, "system", "The payment was never started at the provider.")?;
    Ok(true)
}

/// The last good round, or the first moment there was something to ask when there was no round since. `None`: no payment
/// waits.
fn silent_since(c: &Conn) -> Result<Option<Ms>, StoreError> {
    let sql = "SELECT min(created_at) FROM orders WHERE state IN ('created', 'pending')";
    let oldest: Option<Ms> = c.prepare_cached(sql)?.query_row((), |r| r.get(0))?;
    let last = jobs::last(c, JOB)?.and_then(|run| run.ok_at);
    Ok(oldest.map(|oldest| last.map_or(oldest, |last| last.max(oldest))))
}
