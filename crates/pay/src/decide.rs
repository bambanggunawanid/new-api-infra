//! What operators do with an order: decide it, ask again, clear an alert, look at all of it.

use blance_accounts::{Actor, Entry, OpsVisit, StepUp, audit, note as keep_note, staff_room};
use blance_common::{Ms, OrderId};
use blance_money::Micros;
use blance_shapes::{Code, OrderState};
use blance_store::names::{AccountState, LedgerKind};
use blance_store::once::{self, Once, Wish};
use blance_store::{Conn, Tx};
use blance_vault::Domain;
use rusqlite::OptionalExtension as _;
use serde_json::{Value, json};

use crate::adapter::Contact;
use crate::apply::{CLOSED_PAID, account_state, add_credit};
use crate::ask::{Outcome, Patience};
use crate::contact::order_contact;
use crate::order::Order;
use crate::state::{By, is_decidable};
use crate::trail::{OrderEvent, events};
use crate::{Pay, PayError};

/// The decision about an order in `needs_review`, `expired` or `closed`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    /// Add the credit of the whole order.
    Whole,
    /// Add only what arrived: the whole rupiah that the operator saw. When another amount is known by now, nothing happens.
    Arrived { rupiah: i64 },
    /// No credit from this order. `linked`: the entry of the ledger with which an operator had already added it by hand.
    Close { linked: Option<i64> },
}

/// An order with everything the operators' page shows.
#[derive(Clone, Debug)]
pub struct OrderFile {
    pub order: Order,
    pub events: Vec<OrderEvent>,
    /// The provider's messages, masked, oldest first.
    pub messages: Vec<Message>,
    /// Address and phone given for this payment; empty after the account was erased.
    pub contact: Contact,
}

/// A stored message of a provider.
#[derive(Clone, Debug, PartialEq)]
pub struct Message {
    pub at: Ms,
    /// `create`, `status`, `callback`, `unknown` …
    pub kind: String,
    pub body: Value,
}

impl Pay {
    /// Decides an order. A note is always needed; a fresh code when more is added than the provider has confirmed, and then
    /// staff have a limit for the day (35-security.md 8). The same form twice decides once.
    pub async fn decide(
        &self,
        id: OrderId,
        decision: Decision,
        note: &str,
        by: &OpsVisit,
        step_up: Option<StepUp>,
        once: &str,
    ) -> Result<Order, PayError> {
        let has_code = step_up.is_some_and(|proof| proof.operator == by.operator.row);
        let (note, by, once) = (sentence(note)?, by.clone(), once.to_owned());
        self.store
            .write(move |tx| {
                let mut order = Order::need(tx, id)?;
                if !is_first(tx, &by, "ops:order", &once, &format!("{id}|{decision:?}|{note}"), id.as_str())? {
                    return Ok(order);
                }
                let is_open = is_decidable(order.state)
                    && !(order.state == OrderState::Closed && matches!(decision, Decision::Close { .. }));
                if !is_open {
                    return Err(Code::NotDecidable.into());
                }
                let before = json!({"state": order.state.as_str(), "review": order.review.map(|r| r.as_str())});
                let note_id = keep_note(tx, Some(order.user), &note)?;
                let whole = Micros::rupiah(order.rupiah);
                match decision {
                    Decision::Whole => give(tx, &mut order, whole, &by, has_code, &note)?,
                    Decision::Arrived { rupiah } => {
                        let arrived = order.arrived().ok_or(Code::ReceivedUnknown)?;
                        if arrived != rupiah {
                            return Err(Code::OrderChanged.into());
                        }
                        give(tx, &mut order, Micros::rupiah(arrived), &by, has_code, &note)?;
                    }
                    Decision::Close { linked } => close(tx, &mut order, linked, &by, &note)?,
                }
                let (action, amount) = match decision {
                    Decision::Close { .. } => ("order.closed", None),
                    _ => ("order.credited", Some(order.credited)),
                };
                let after = json!({"state": order.state.as_str(), "linked": order.linked_ledger_id});
                let target = ("order", id.as_str());
                let entry = Entry {
                    before: Some(before),
                    after: Some(after),
                    amount,
                    note: Some(note_id),
                    ..entry(&by, action, target)
                };
                audit(tx, &entry)?;
                Order::need(tx, id)
            })
            .await
    }

    /// Asks the provider about any order, whatever its state (PAR-128).
    pub async fn recheck(&self, id: OrderId, by: &OpsVisit) -> Result<Outcome, PayError> {
        let (visit, actor) = (by.clone(), by.operator.actor());
        self.store
            .write(move |tx| {
                Order::need(tx, id)?;
                Ok::<_, PayError>(audit(tx, &entry(&visit, "order.asked", ("order", id.as_str())))?)
            })
            .await?;
        self.refresh(id, &actor, Patience::Seconds(20), None).await
    }

    /// The operator has dealt with what the alert says. The same cause does not raise it again (PAR-221).
    pub async fn clear_alert(&self, id: OrderId, note: &str, by: &OpsVisit) -> Result<Order, PayError> {
        let (note, by) = (sentence(note)?, by.clone());
        self.store
            .write(move |tx| {
                let mut order = Order::need(tx, id)?;
                if order.alert.is_none() {
                    return Err(Code::NoAlert.into());
                }
                let note_id = keep_note(tx, Some(order.user), &note)?;
                order.set_alert(tx, None)?;
                order.remark(tx, &by.operator.actor(), &format!("Alert cleared: {note}"))?;
                audit(tx, &Entry { note: Some(note_id), ..entry(&by, "order.alert_cleared", ("order", id.as_str())) })?;
                Order::need(tx, id)
            })
            .await
    }

    /// Everything about an order, for the operators' page (PAR-127).
    pub async fn file(&self, id: OrderId, _by: &OpsVisit) -> Result<OrderFile, PayError> {
        self.store
            .read(move |c| {
                let order = Order::need(c, id)?;
                Ok(OrderFile {
                    events: events(c, id)?,
                    messages: messages(c, id)?,
                    contact: order_contact(c, id)?,
                    order,
                })
            })
            .await
    }
}

/// Adds credit by the hand of an operator.
fn give(tx: &Tx, order: &mut Order, amount: Micros, by: &OpsVisit, has_code: bool, note: &str) -> Result<(), PayError> {
    if account_state(tx, order.user)? == Some(AccountState::Erased) {
        return Err(Code::AccountErased.into());
    }
    if order.linked_ledger_id.is_some() {
        // The provider reports the same money later on; it is there already.
        return Err(Code::AlreadyAddedByHand.into());
    }
    let unconfirmed = amount.minus_or_zero(Micros::rupiah(order.arrived().unwrap_or(0)));
    if unconfirmed.is_positive() {
        if !has_code {
            return Err(Code::StepUpRequired.into());
        }
        if let Some(room) = staff_room(tx, by.operator.row)?.filter(|room| unconfirmed > *room) {
            return Err(PayError::StaffLimit(room));
        }
    }
    if order.state == OrderState::Closed {
        // Adding the credit after all is the answer to "money arrived for a closed payment".
        order.drop_alert(tx, CLOSED_PAID)?;
    }
    let actor = by.operator.actor();
    let text = format!("{} of credit added: {note}", blance_money::text::rupiah(amount));
    add_credit(tx, order, amount, By::Operator, &actor, &actor, &text).map_err(PayError::from)
}

fn close(tx: &Tx, order: &mut Order, linked: Option<i64>, by: &OpsVisit, note: &str) -> Result<(), PayError> {
    if let Some(row) = linked {
        let sql = "SELECT user_id = ?2 AND kind = ?3 AND NOT EXISTS (SELECT 1 FROM orders WHERE linked_ledger_id = ?1)
                   FROM ledger WHERE id = ?1";
        let fits: Option<bool> =
            tx.prepare_cached(sql)?.query_row((row, order.user, LedgerKind::Add), |r| r.get(0)).optional()?;
        if fits != Some(true) {
            return Err(Code::LedgerEntryInvalid.into());
        }
    }
    let how = if linked.is_some() { "Closed, already added by hand" } else { "Closed without credit" };
    order.go(tx, OrderState::Closed, By::Operator, &by.operator.actor(), &format!("{how}: {note}"))?;
    tx.prepare_cached("UPDATE orders SET linked_ledger_id = ?2, review_reason = NULL WHERE id = ?1")?
        .execute((order.id, linked))?;
    order.linked_ledger_id = linked;
    Ok(())
}

/// PAR-120: a note has at least three characters. The trail and the log keep at most 500.
pub(crate) fn sentence(note: &str) -> Result<String, PayError> {
    let note: String = note.trim().chars().take(500).collect();
    if note.chars().count() < 3 { Err(Code::NoteRequired.into()) } else { Ok(note) }
}

pub(crate) fn entry<'a>(by: &'a OpsVisit, action: &'a str, target: (&'a str, &'a str)) -> Entry<'a> {
    Entry::new(Actor::Operator(by), action, target)
}

/// Whether this form is sent for the first time. `false`: it is done already. The same form with other contents is refused.
pub(crate) fn is_first(
    tx: &Tx,
    by: &OpsVisit,
    scope: &str,
    form: &str,
    body: &str,
    answer: &str,
) -> Result<bool, PayError> {
    if form.is_empty() {
        return Err(Code::InvalidRequest.into());
    }
    let vault = tx.vault();
    let wish = Wish {
        scope,
        actor: &by.operator.name,
        token: &vault.mac(Domain::FormToken, form.as_bytes()),
        body_hash: &vault.mac(Domain::FormToken, body.as_bytes()),
    };
    match once::first(tx, &wish, answer)? {
        Once::First => Ok(true),
        Once::Again { .. } => Ok(false),
        Once::Conflict => Err(PayError::FormUsed),
    }
}

fn messages(c: &Conn, id: OrderId) -> Result<Vec<Message>, PayError> {
    let sql = "SELECT at, kind, body FROM order_payloads WHERE order_id = ?1 ORDER BY id LIMIT 200";
    let mut statement = c.prepare_cached(sql)?;
    let rows = statement.query_map([id], |r| {
        let body: String = r.get(2)?;
        Ok(Message { at: r.get(0)?, kind: r.get(1)?, body: serde_json::from_str(&body).unwrap_or(Value::String(body)) })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}
