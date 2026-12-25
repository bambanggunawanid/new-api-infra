//! Taking credit back after a refund or a chargeback, whole or in parts (PAR-131).

use blance_accounts::{Entry, OpsVisit, StepUp, audit, note as keep_note};
use blance_common::OrderId;
use blance_money::Micros;
use blance_money::text::rupiah;
use blance_shapes::{Code, Notice, OrderState};
use blance_store::ledger::{self, Debit, DebitFor};
use blance_store::outbox::To;
use serde_json::json;

use crate::apply::{NOT_PAID_ANY_MORE, REFUNDED};
use crate::decide::{entry, is_first, sentence};
use crate::order::Order;
use crate::state::By;
use crate::trail::tell;
use crate::{Pay, PayError};

impl Pay {
    /// Takes back credit of an order, owners only: at most what is left of it, and at most what the customer has free at this moment. So
    /// less than `amount` may be taken; [`Order::taken_back`] says how much it was.
    ///
    /// `expected_taken_back` is what the operator saw before. When it is different by now, somebody else was faster, and
    /// nothing happens.
    pub async fn reverse(
        &self,
        id: OrderId,
        amount: Micros,
        expected_taken_back: Micros,
        note: &str,
        by: &OpsVisit,
        step_up: StepUp,
        once: &str,
    ) -> Result<Order, PayError> {
        if step_up.operator != by.operator.row {
            return Err(Code::StepUpRequired.into());
        }
        // Taking credit is for owners, on every way (30-accounts.md 12).
        if !by.operator.is_owner() {
            return Err(Code::OwnerRequired.into());
        }
        if !amount.is_positive() {
            return Err(Code::AmountInvalid.into());
        }
        let (note, by, once) = (sentence(note)?, by.clone(), once.to_owned());
        self.store
            .write(move |tx| {
                let mut order = Order::need(tx, id)?;
                let body = format!("{id}|{amount:?}|{expected_taken_back:?}|{note}");
                if !is_first(tx, &by, "ops:reverse", &once, &body, id.as_str())? {
                    return Ok(order);
                }
                if !order.left().is_positive() {
                    return Err(Code::NotReversible.into());
                }
                if order.taken_back != expected_taken_back {
                    return Err(Code::OrderChanged.into());
                }
                if amount > order.left() {
                    return Err(PayError::TooMuchToTake(order.left()));
                }
                // What running requests hold stays (40-payments.md 5).
                let take = amount.min(ledger::wallet(tx, order.user)?.free);
                if !take.is_positive() {
                    return Err(Code::NothingToReverse.into());
                }
                let note_id = keep_note(tx, Some(order.user), &note)?;
                let actor = by.operator.actor();
                let why = DebitFor::Reversal(id);
                let posted = ledger::debit(tx, &Debit { user: order.user, why, amount: take, actor: actor.clone() })?;
                let before = json!({"state": order.state.as_str(), "taken_back": order.taken_back});
                order.taken_back += take;
                let rest = match order.left() {
                    Micros::ZERO => String::new(),
                    left => format!(", {} are left", rupiah(left)),
                };
                let text = format!("{} taken back{rest}: {note}", rupiah(take));
                order.go(tx, OrderState::Reversed, By::Operator, &actor, &text)?;
                order.drop_alert(tx, REFUNDED)?;
                order.drop_alert(tx, NOT_PAID_ANY_MORE)?;
                let notice = Notice::CreditTakenBack {
                    amount_idr_micro: take,
                    balance_idr_micro: posted.balance_after,
                    // The operator's note is for the operators.
                    reason: format!("The payment {id} was paid back or cancelled."),
                };
                tell(tx, To::Customer(order.user), &notice, &format!("back:{id}:{}", order.taken_back.get()));
                let after = json!({"state": order.state.as_str(), "taken_back": order.taken_back});
                let entry = Entry {
                    before: Some(before),
                    after: Some(after),
                    amount: Some(-take),
                    note: Some(note_id),
                    ..entry(&by, "order.reversed", ("order", id.as_str()))
                };
                audit(tx, &entry)?;
                Ok(order)
            })
            .await
    }
}
