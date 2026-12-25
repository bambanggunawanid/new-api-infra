//! What a provider's answer does to an order: one transaction that reads the order again, so that any number of callbacks,
//! jobs and customers at the same moment end in one credit.

use blance_common::{OrderId, UserId};
use blance_money::Micros;
use blance_money::text::rupiah;
use blance_shapes::{Notice, OrderState};
use blance_store::ledger::{self, Credit, CreditFrom, LedgerError};
use blance_store::names::AccountState;
use blance_store::outbox::To;
use blance_store::{Conn, StoreError, Tx};
use rusqlite::OptionalExtension as _;

use crate::adapter::{PaymentState, ProviderStatus};
use crate::arrived::{self, share_text};
use crate::ask::{Asked, Outcome, count};
use crate::order::{Order, Review};
use crate::state::{By, is_open, is_payable};
use crate::trail::{keep, tell};
use crate::{PayError, mask};

/// A payment that was closed by an operator stays closed.
pub(crate) const CLOSED_PAID: &str = "Money arrived for a payment that an operator had closed. Nothing was credited. Settle it with the customer, then clear this alert.";
/// Credit that was added is never taken back by itself (PAR-220).
pub(crate) const REFUNDED: &str =
    "The provider reports that this payment was paid back. Check it there, and take the credit back if it was.";
/// Duitku has no word for "paid back"; all it can say is that a payment is not paid.
pub(crate) const NOT_PAID_ANY_MORE: &str = "The provider had confirmed this payment and now says that it is not paid. Check it there, and take the credit back if no money came.";

/// How the alert about a message begins whose question the provider has not answered for hours.
pub(crate) const UNANSWERED: &str = "The provider sent a signed message about this payment";

/// Applies an answer of the provider to the order as it is now.
pub(crate) fn apply(
    tx: &Tx,
    id: OrderId,
    status: &ProviderStatus,
    asked: &Asked,
    actor: &str,
) -> Result<Outcome, PayError> {
    use PaymentState::{Accepted, Expired, Failed, Paid, Refunded, Underpaid, Unknown, Waiting};
    let mut order = Order::need(tx, id)?;
    count(tx, id, None)?;
    // The answer must be about this order and this payment (PAR-215, PAR-216).
    let known = order.provider_ref.as_ref().or(asked.reference.as_ref());
    let fits = status.order == id.as_str()
        && !status.reference.is_empty()
        && known.is_none_or(|reference| *reference == status.reference);
    if !fits {
        return other_payment(tx, &order, status, actor);
    }
    if status.state != Waiting || order.provider_state.as_deref() != Some(&status.word) {
        keep(tx, id.as_str(), order.provider, "status", &status.record)?;
    }
    let word: String = mask::scrub(&status.word).chars().take(40).collect();
    tx.prepare_cached("UPDATE orders SET provider_state = ?2, fee = coalesce(?3, fee) WHERE id = ?1")?
        .execute((id, &word, status.fee))?;
    if order.provider_ref.is_none() && !reference_is_taken(tx, &order, &status.reference)? {
        // The answer to the creation was lost; this is the number that belongs to the order.
        tx.prepare_cached("UPDATE orders SET provider_ref = ?2 WHERE id = ?1")?.execute((id, &status.reference))?;
        order.provider_ref = Some(status.reference.clone());
    }
    if arrived::is_outdated(&order, status, asked) {
        return Ok(Outcome::Unchanged);
    }
    if status.state != Unknown {
        answered(tx, &mut order, asked)?;
    }
    if !order.credited.is_positive() {
        arrived::note(tx, &mut order, status)?;
    }
    match status.state {
        Refunded => {
            // Taken back completely: there is nothing left to do.
            let is_settled = order.credited.is_positive() && order.left().is_zero();
            alert(&mut order, tx, actor, (!is_settled).then_some(REFUNDED))
        }
        Failed | Expired | Waiting if order.credited.is_positive() => {
            // What an operator added without the provider was never confirmed.
            let was_paid = order.arrived().is_some() && order.left().is_positive();
            alert(&mut order, tx, actor, was_paid.then_some(NOT_PAID_ANY_MORE))
        }
        Paid | Underpaid | Accepted if order.state == OrderState::Closed => paid_after_the_end(tx, order, actor),
        Paid | Underpaid | Accepted if !is_payable(order.state) => Ok(Outcome::Unchanged),
        Paid => confirm(tx, order, status, actor),
        // The rest may still come.
        Underpaid if is_open(order.state) && order.expires_at > tx.now() => Ok(Outcome::Waiting),
        Underpaid => to_review(tx, order, Review::Underpaid, actor, &share_text(status)),
        Accepted => to_review(tx, order, Review::ManualAccept, actor, &share_text(status)),
        // The invoice has ended, and the part that came is still the customer's money (PAR-227).
        Expired | Failed if is_payable(order.state) && order.had_arrived() => {
            to_review(tx, order, Review::Underpaid, actor, "The provider has ended the payment.")
        }
        Expired if is_open(order.state) => {
            order.go(tx, OrderState::Expired, By::Itself, actor, "The provider says that the time is over.")?;
            Ok(Outcome::Expired)
        }
        Failed if is_open(order.state) => {
            let note = "The provider says that the payment did not go through.";
            order.go(tx, OrderState::Failed, By::Itself, actor, note)?;
            Ok(Outcome::Failed)
        }
        Waiting if is_open(order.state) => Ok(Outcome::Waiting),
        _ => Ok(Outcome::Unchanged),
    }
}

/// Raises an alert, if there is one and its cause is new.
fn alert(order: &mut Order, tx: &Tx, actor: &str, what: Option<&str>) -> Result<Outcome, PayError> {
    let Some(what) = what else { return Ok(Outcome::Unchanged) };
    Ok(if order.raise(tx, actor, what)? { Outcome::Alert } else { Outcome::Unchanged })
}

/// Not about this payment: noted, and nothing else.
fn other_payment(tx: &Tx, order: &Order, status: &ProviderStatus, actor: &str) -> Result<Outcome, PayError> {
    const OTHER: &str = "Ignored: the provider's answer was about another payment.";
    let (about, reference) = (mask::shown(&status.order), mask::shown(&status.reference));
    tracing::error!(order = %order.id, about, reference, "an answer about another payment");
    keep(tx, order.id.as_str(), order.provider, "status:other", &status.record)?;
    if !order.was_noted(tx, OTHER)? {
        order.remark(tx, actor, OTHER)?;
    }
    tx.prepare_cached("UPDATE orders SET last_error = ?2 WHERE id = ?1")?.execute((order.id, OTHER))?;
    Ok(Outcome::OtherPayment)
}

/// The provider has answered: the signed message is dealt with, unless a newer one came while we asked.
fn answered(tx: &Tx, order: &mut Order, asked: &Asked) -> Result<(), PayError> {
    if order.told_at.is_none() || order.told_at != asked.told_at {
        return Ok(());
    }
    order.drop_alert(tx, UNANSWERED)?;
    tx.prepare_cached("UPDATE orders SET told_at = NULL, told_ref = NULL WHERE id = ?1")?.execute([order.id])?;
    (order.told_at, order.told_ref) = (None, None);
    Ok(())
}

/// Money for an order that an operator has closed. When its credit was added by hand, this is that payment, and only a
/// difference is worth an alert.
fn paid_after_the_end(tx: &Tx, mut order: Order, actor: &str) -> Result<Outcome, PayError> {
    let Some(entry) = order.linked_ledger_id else { return alert(&mut order, tx, actor, Some(CLOSED_PAID)) };
    let sql = "SELECT amount FROM ledger WHERE id = ?1";
    let added: Micros = tx.prepare_cached(sql)?.query_row([entry], |r| r.get(0))?;
    if let Some(arrived) = order.arrived().map(Micros::rupiah).filter(|arrived| *arrived != added) {
        let (arrived, added) = (rupiah(arrived), rupiah(added));
        let what = format!(
            "{arrived} arrived for this payment, and {added} had been added by hand for it (entry {entry} of the ledger). Nothing more was credited. Settle the difference with the customer, then clear this alert."
        );
        return alert(&mut order, tx, actor, Some(&what));
    }
    let note = format!("The payment arrived. Its credit had been added by hand before (entry {entry} of the ledger).");
    if !order.was_noted(tx, &note)? {
        order.remark(tx, actor, &note)?;
    }
    Ok(Outcome::Unchanged)
}

/// The provider says "paid": credit when everything fits, else a person looks at it.
fn confirm(tx: &Tx, mut order: Order, status: &ProviderStatus, actor: &str) -> Result<Outcome, PayError> {
    if order.provider_ref.is_none() {
        // Another order has this number.
        return to_review(tx, order, Review::DuplicateReference, actor, "");
    }
    if let Some((review, note)) = arrived::problem(&order, status) {
        return to_review(tx, order, review, actor, &note);
    }
    if account_state(tx, order.user)? == Some(AccountState::Erased) {
        return to_review(tx, order, Review::AccountErased, actor, "");
    }
    let note = format!("The provider confirmed the payment ({}).", status.word);
    let (whole, payer) = (Micros::rupiah(order.rupiah), format!("payment:{}", order.provider));
    match add_credit(tx, &mut order, whole, By::Itself, &payer, actor, &note) {
        Ok(()) => Ok(Outcome::Credited),
        Err(CreditFailed::Ledger(LedgerError::TooLarge)) => to_review(tx, order, Review::BalanceLimit, actor, ""),
        Err(CreditFailed::Ledger(LedgerError::Conflict)) => to_review(tx, order, Review::LedgerConflict, actor, ""),
        Err(CreditFailed::Ledger(error)) => Err(error.into()),
        Err(CreditFailed::Order(error)) => Err(error),
    }
}

/// Money and state in one: the ledger, the order, the trail and the customer's notice.
pub(crate) fn add_credit(
    tx: &Tx,
    order: &mut Order,
    amount: Micros,
    by: By,
    payer: &str,
    actor: &str,
    note: &str,
) -> Result<(), CreditFailed> {
    let credit = Credit { user: order.user, from: CreditFrom::Topup(order.id), amount, actor: payer.to_owned() };
    let posted = ledger::credit(tx, &credit).map_err(CreditFailed::Ledger)?;
    (order.credited, order.credited_at) = (amount, Some(tx.now()));
    order.go(tx, OrderState::Credited, by, actor, note).map_err(CreditFailed::Order)?;
    tx.prepare_cached("UPDATE orders SET last_error = NULL, review_reason = NULL WHERE id = ?1")
        .and_then(|mut statement| statement.execute([order.id]))
        .map_err(|error| CreditFailed::Order(error.into()))?;
    let notice = Notice::PaymentCredited {
        order_id: order.id,
        amount_idr: amount.whole_rupiah(),
        balance_idr_micro: posted.balance_after,
    };
    tell(tx, To::Customer(order.user), &notice, &format!("paid:{}", order.id));
    Ok(())
}

pub(crate) enum CreditFailed {
    /// Nothing was changed.
    Ledger(LedgerError),
    /// The transaction must end.
    Order(PayError),
}

impl From<CreditFailed> for PayError {
    fn from(failed: CreditFailed) -> Self {
        match failed {
            CreditFailed::Ledger(error) => error.into(),
            CreditFailed::Order(error) => error,
        }
    }
}

/// Puts the order aside for an operator and tells both sides.
pub(crate) fn to_review(
    tx: &Tx,
    mut order: Order,
    review: Review,
    actor: &str,
    note: &str,
) -> Result<Outcome, PayError> {
    let text = format!("{} {note}", review.says());
    order.go(tx, OrderState::NeedsReview, By::Itself, actor, text.trim())?;
    tx.prepare_cached("UPDATE orders SET review_reason = ?2 WHERE id = ?1")?.execute((order.id, review.as_str()))?;
    let notice = Notice::OrderReview {
        order_id: order.id,
        amount_idr: order.rupiah,
        provider: order.provider.to_string(),
        reason: review.says().to_owned(),
    };
    tell(tx, To::Operators, &notice, &format!("review:{}", order.id));
    let notice = Notice::PaymentProblem { order_id: order.id, amount_idr: order.rupiah };
    tell(tx, To::Customer(order.user), &notice, &format!("review:{}", order.id));
    Ok(Outcome::Review)
}

pub(crate) fn reference_is_taken(tx: &Tx, order: &Order, reference: &str) -> Result<bool, StoreError> {
    let sql = "SELECT EXISTS (SELECT 1 FROM orders WHERE provider = ?1 AND provider_ref = ?2 AND id <> ?3)";
    Ok(tx.prepare_cached(sql)?.query_row((order.provider, reference, order.id), |r| r.get(0))?)
}

pub(crate) fn account_state(c: &Conn, user: UserId) -> Result<Option<AccountState>, StoreError> {
    let sql = "SELECT state FROM users WHERE id = ?1";
    Ok(c.prepare_cached(sql)?.query_row([user], |r| r.get(0)).optional()?)
}
