//! Compares our orders with the providers' own books. After a restore the database is older than the money: orders may be
//! missing, or still wait although they were paid (40-payments.md 15).

use std::time::Duration;

use blance_accounts::{Entry, OpsVisit, audit, note as keep_note};
use blance_common::{Ms, OrderId};
use blance_shapes::Code;
use blance_store::names::PayProvider;
use blance_store::{Conn, StoreError, Tx, jobs};
use serde_json::{Value, json};

use crate::ask::{Outcome, Patience};
use crate::decide::{entry, sentence};
use crate::order::Order;
use crate::poll::{Answers, PollReport, Silent};
use crate::state::is_payable;
use crate::unknown::{Trace, remember};
use crate::{Pay, PayError};

/// The row of `job_runs` that says since when payments have to be compared: `{"from": …, "done": false}`.
const RESTORED: &str = "payments_restored";
/// Orders that are asked about in one comparison.
const MOST: u32 = 5_000;
/// Orders without an answer that are named; of the others the number is told.
const NAMED: usize = 20;

/// What a comparison found.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReconcileReport {
    /// Our own open and late orders: what the questions about them did.
    pub orders: PollReport,
    /// Entries in the providers' lists for which money came.
    pub listed: u32,
    /// Orders of ours that were credited or put aside because of an entry in a list.
    pub found: u32,
    /// Order numbers with money that are not in the database: the operators were told.
    pub unknown: Vec<String>,
    /// Providers without a list: their portal has to be compared by hand.
    pub without_list: Vec<PayProvider>,
    /// What did not work. While something stands here, the comparison is not complete.
    pub problems: Vec<String>,
}

/// Asks for a comparison: `blance-server after-restore` calls this in its transaction, with the time of the backup. Until
/// it is done no new payment begins.
pub fn ask_for_reconcile(tx: &Tx, from: Ms) -> Result<(), StoreError> {
    let from = wanted(tx)?.map_or(from, |old| old.min(from));
    jobs::finished(tx, RESTORED, None, Some(&json!({"from": from.get(), "done": false})))
}

/// Whether payments wait for the comparison after a restore.
pub fn is_waiting_for_reconcile(c: &Conn) -> Result<bool, StoreError> {
    Ok(wanted(c)?.is_some())
}

fn wanted(c: &Conn) -> Result<Option<Ms>, StoreError> {
    let run = jobs::last(c, RESTORED)?.filter(|run| run.data["done"] == false);
    Ok(run.and_then(|run| run.data.get("from").and_then(Value::as_i64)).map(Ms::new))
}

fn finish(tx: &Tx, from: Ms) -> Result<(), StoreError> {
    // Compared from a later moment than was asked for: something may still be missing.
    if wanted(tx)?.is_some_and(|wanted| from <= wanted) {
        jobs::finished(tx, RESTORED, None, Some(&json!({"from": from.get(), "done": true})))?;
    }
    Ok(())
}

impl Pay {
    /// Compares everything since `from`. It may run at any time and as often as somebody wants: nothing counts twice.
    pub async fn reconcile(&self, from: Ms) -> Result<ReconcileReport, PayError> {
        let mut report = ReconcileReport::default();
        let ours = self.store.read(move |c| open_or_late(c, from)).await?;
        if ours.len() >= MOST as usize {
            report.problems.push(format!("only {MOST} orders were asked about; the rest comes next time"));
        }
        let answers = self.ask_all(&ours, &Silent::default()).await;
        report.orders.add(&answers);
        report.problems.extend(without_answer(&answers));
        for adapter in &self.adapters {
            let provider = adapter.name();
            let listed = match adapter.list(from, self.store.now()).await {
                Ok(Some(listed)) => listed,
                Ok(None) => {
                    report.without_list.push(provider);
                    continue;
                }
                Err(error) => {
                    self.note_trouble(provider, &error).await;
                    report.problems.push(format!("the list of {provider} could not be read: {error}"));
                    continue;
                }
            };
            for payment in listed.into_iter().filter(|p| p.state.means_money()) {
                report.listed += 1;
                // Another shop may use the same merchant account; its numbers mean nothing here.
                let Ok(id) = payment.order.parse::<OrderId>() else { continue };
                let known = self.store.read(move |c| Order::find(c, id)).await?;
                match known {
                    Some(order) if order.provider == provider && is_payable(order.state) => {
                        let reference = Some(payment.reference.clone());
                        match self.refresh(id, "system", Patience::Seconds(20), reference).await {
                            Ok(Outcome::Credited | Outcome::Review) => report.found += 1,
                            Ok(Outcome::NoAnswer { .. } | Outcome::Busy) | Err(_) => {
                                report.problems.push(format!("{id} is paid in the list, but could not be asked about"));
                            }
                            _ => {}
                        }
                    }
                    Some(_) => {}
                    None => {
                        report.unknown.push(id.to_string());
                        self.store.write(move |tx| remember(tx, provider, &Trace::from(&payment))).await?;
                    }
                }
            }
        }
        if report.problems.is_empty() {
            self.store.write(move |tx| finish(tx, from)).await?;
        }
        tracing::info!(?report, "payments were compared with the providers");
        Ok(report)
    }

    /// The same, asked for by an operator: the log says who, and what came of it.
    pub async fn compare(&self, from: Ms, by: &OpsVisit) -> Result<ReconcileReport, PayError> {
        let report = self.reconcile(from).await?;
        let after = json!({
            "asked": report.orders.asked, "credited": report.orders.credited, "listed": report.listed,
            "found": report.found, "unknown": report.unknown.len(), "problems": report.problems.len(),
        });
        let by = by.clone();
        self.store
            .write(move |tx| {
                let since = from.rfc3339();
                audit(tx, &Entry { after: Some(after), ..entry(&by, "payments.compared", ("payments", &since)) })
            })
            .await?;
        Ok(report)
    }

    /// The job behind [`ask_for_reconcile`]: tries every minute until the comparison is complete.
    pub(crate) async fn reconcile_when_asked(&self) -> Result<(), String> {
        let from = self.store.read(wanted).await.map_err(|error| error.to_string())?;
        let Some(from) = from else { return Ok(()) };
        let report = self.reconcile(from).await.map_err(|error| error.to_string())?;
        if report.problems.is_empty() { Ok(()) } else { Err(report.problems.join("; ").chars().take(500).collect()) }
    }

    /// Lets new payments begin although the comparison is not complete, for example because a provider's list does not
    /// work. The operator, an owner, compares with the provider's portal by hand.
    pub async fn stop_waiting_for_reconcile(&self, note: &str, by: &OpsVisit) -> Result<(), PayError> {
        if !by.operator.is_owner() {
            return Err(Code::OwnerRequired.into());
        }
        let (note, by) = (sentence(note)?, by.clone());
        self.store
            .write(move |tx| {
                let Some(from) = wanted(tx)? else { return Ok(()) };
                finish(tx, from)?;
                let note = Some(keep_note(tx, None, &note)?);
                Ok(audit(tx, &Entry { note, ..entry(&by, "payments.not_compared", ("payments", &from.rfc3339())) })?)
            })
            .await
    }
}

/// The orders that got no answer: a clear "no" about one payment is one, silence is not.
fn without_answer(answers: &Answers) -> Option<String> {
    let is_open = |answer: &Result<Outcome, PayError>| {
        matches!(answer, Err(_) | Ok(Outcome::NoAnswer { outage: true } | Outcome::Busy | Outcome::NotConnected))
    };
    let open: Vec<&str> = answers.iter().filter(|(_, answer)| is_open(answer)).map(|(id, _)| id.as_str()).collect();
    let more = open.len().saturating_sub(NAMED);
    let rest = if more > 0 { format!(" and {more} more") } else { String::new() };
    let names = open.get(..NAMED).unwrap_or(&open).join(", ");
    (!open.is_empty()).then(|| format!("no answer about {names}{rest}"))
}

/// Every order that can still become credit and is not older than a day before the moment asked for.
fn open_or_late(c: &Conn, from: Ms) -> Result<Vec<(OrderId, PayProvider)>, PayError> {
    let sql = "SELECT id, provider FROM orders WHERE (provider_ref IS NOT NULL OR told_ref IS NOT NULL OR provider = 'duitku')
                 AND (state IN ('created', 'pending') OR told_at IS NOT NULL
                      OR (state IN ('expired', 'cancelled', 'failed') AND expires_at > ?1))
               ORDER BY coalesce(checked_at, 0), id LIMIT ?2";
    let mut statement = c.prepare_cached(sql)?;
    let since = from.minus(Duration::from_secs(24 * 3_600));
    let rows = statement.query_map((since, MOST), |r| Ok((r.get(0)?, r.get(1)?)))?;
    Ok(rows.collect::<Result<_, _>>()?)
}
