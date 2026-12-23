//! Payments that a provider knows and this database does not: after a restore they are the money of real customers.

use blance_accounts::{Entry, OpsVisit, audit, note as keep_note};
use blance_common::{Id, Ms, OrderId, UserId, Usr};
use blance_money::Micros;
use blance_shapes::{Code, Notice, OrderState};
use blance_store::names::{AccountState, PayMethod, PayMode, PayProvider, Word};
use blance_store::outbox::To;
use blance_store::{Conn, StoreError, Tx};
use rusqlite::OptionalExtension as _;
use serde_json::{Value, json};

use crate::adapter::{Adapters, Callback, PaymentState, ProviderPayment, ProviderStatus, Question, sign};
use crate::apply::add_credit;
use crate::arrived;
use crate::decide::{entry, is_first, sentence};
use crate::mask::{short, shown, stored};
use crate::order::Order;
use crate::state::By;
use crate::trail::{Kept, event, keep, put, stored_number, tell};
use crate::{Pay, PayError};

/// The kind of a stored message that nobody has dealt with, and the mark that somebody has.
const UNKNOWN: &str = "unknown";
const SETTLED: &str = "settled";

/// A payment without an order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnknownPayment {
    /// What it is called here, for [`Pay::assign_unknown`] and [`Pay::settle_unknown`].
    pub id: String,
    /// The order number that the provider names, masked when it looks like a person; it may be empty. It may be from
    /// another shop with the same merchant account, and several payments may have the same one.
    pub order: String,
    pub provider: PayProvider,
    /// The provider's own number.
    pub reference: String,
    /// Whole rupiah, without a fee that the customer paid.
    pub amount: Option<i64>,
    /// The provider's word for its state.
    pub word: String,
    /// User name and masked address, when the provider's list has them.
    pub contact: String,
    pub at: Ms,
    /// Whether it has one of our order numbers, so that it can be given to a customer.
    pub is_ours: bool,
}

/// What is known about such a payment, from a callback or from a list.
pub(crate) struct Trace<'a> {
    pub order: &'a str,
    pub reference: &'a str,
    pub amount: Option<i64>,
    pub state: PaymentState,
    pub word: &'a str,
    pub contact: &'a str,
    pub record: &'a Value,
}

impl<'a> From<&'a Callback> for Trace<'a> {
    fn from(c: &'a Callback) -> Self {
        let (order, reference, word) = (&c.order, &c.reference, &c.word);
        Self { order, reference, amount: c.amount, state: c.state, word, contact: "", record: &c.record }
    }
}

impl<'a> From<&'a ProviderPayment> for Trace<'a> {
    fn from(p: &'a ProviderPayment) -> Self {
        let (order, reference, word) = (&p.order, &p.reference, &p.word);
        Self { order, reference, amount: p.amount, state: p.state, word, contact: &p.contact, record: &p.record }
    }
}

impl Trace<'_> {
    /// The provider's own number names a payment. An order number does not: it may be empty, and masked ones look alike.
    fn id(&self, provider: PayProvider) -> String {
        let name = if self.reference.is_empty() { format!("order:{}", self.order) } else { self.reference.to_owned() };
        sign::sha256(format!("{provider}|{name}").as_bytes())[..24].to_owned()
    }
}

/// Keeps the trace of a payment and tells the operators once, when it may be money (40-payments.md 6).
pub(crate) fn remember(tx: &Tx, provider: PayProvider, trace: &Trace<'_>) -> Result<(), StoreError> {
    let (id, is_money) = (trace.id(provider), trace.state.means_money());
    let begin = |text: &str, most: usize| text.chars().take(most).collect::<String>();
    let message = json!({
        "id": id, "reference": begin(trace.reference, 100), "amount": trace.amount, "status": begin(trace.word, 40),
        "contact": begin(trace.contact, 200), "money": is_money, "message": short(trace.record),
    });
    let kept = keep(tx, trace.order, provider, UNKNOWN, &message)?;
    if !is_money {
        return Ok(());
    }
    if kept == Kept::Full {
        // However many messages came before: the newest one about money stays, in the place of the older ones.
        let sql = "DELETE FROM order_payloads WHERE kind = ?1 AND body ->> '$.id' = ?2 AND body ->> '$.money' = 1";
        tx.prepare_cached(sql)?.execute((UNKNOWN, &id))?;
        put(tx, &stored_number(trace.order), provider, UNKNOWN, &stored(&message))?;
    }
    if !is_settled(tx, &id)? {
        let order = Some(shown(trace.order)).filter(|o| !o.is_empty()).unwrap_or_else(|| shown(trace.reference));
        let notice = Notice::UnknownPayment { order, amount_idr: trace.amount, provider: provider.to_string() };
        tell(tx, To::Operators, &notice, &format!("unknown:{provider}:{id}"));
    }
    Ok(())
}

fn is_settled(c: &Conn, id: &str) -> Result<bool, StoreError> {
    let sql = "SELECT EXISTS (SELECT 1 FROM order_payloads WHERE kind = ?1 AND body ->> '$.id' = ?2)";
    Ok(c.prepare_cached(sql)?.query_row((SETTLED, id), |r| r.get(0))?)
}

impl Pay {
    /// Payments for orders that are not here and that nobody has dealt with, newest first, at most 200.
    pub async fn unknown_payments(&self, _by: &OpsVisit) -> Result<Vec<UnknownPayment>, PayError> {
        Ok(self.store.read(|c| unknown(c, None)).await?)
    }

    /// Gives such a payment to a customer: the provider is asked again, and what it confirms is credited under that order
    /// number, so it can never count twice. `id` is [`UnknownPayment::id`]; the payment must have one of our order numbers.
    pub async fn assign_unknown(
        &self,
        id: &str,
        customer: Id<Usr>,
        note: &str,
        by: &OpsVisit,
        once: &str,
    ) -> Result<Order, PayError> {
        let (note, name) = (sentence(note)?, id.to_owned());
        let found = self.store.read(move |c| unknown(c, Some(&name))).await?.into_iter().next();
        let Some(payment) = found else {
            // The same form again, after it has worked.
            let name = id.to_owned();
            return self.store.read(move |c| Order::need(c, order_of(c, &name)?)).await;
        };
        let order: OrderId = payment.order.parse().map_err(|_| Code::InvalidRequest)?;
        let adapter = self.adapter(payment.provider).ok_or(Code::MethodUnavailable)?;
        let status = self.ask_unknown(adapter, order, &payment).await?;
        let version = if let Adapters::Duitku(duitku) = adapter { Some(duitku.version()) } else { None };
        let (by, once, mode) = (by.clone(), once.to_owned(), adapter.mode());
        self.store
            .write(move |tx| {
                let body = format!("{}|{customer}|{note}", payment.id);
                if is_first(tx, &by, "ops:assign", &once, &body, order.as_str())? {
                    if is_settled(tx, &payment.id)? {
                        return Err(Code::OrderChanged.into());
                    }
                    assign(tx, order, (payment.provider, mode, version), customer, &status, &by, &note)?;
                }
                Order::need(tx, order)
            })
            .await
    }

    /// The provider's own word about it. Only a payment that it confirms completely can be given to somebody.
    async fn ask_unknown(
        &self,
        adapter: &Adapters,
        order: OrderId,
        payment: &UnknownPayment,
    ) -> Result<ProviderStatus, PayError> {
        let reference = Some(payment.reference.clone()).filter(|r| !r.is_empty());
        let question = Question { order, reference, mode: adapter.mode(), rupiah: None, expires_at: self.store.now() };
        let _turn = self.turns.soon(order, std::time::Duration::from_secs(20)).await.ok_or(PayError::Busy)?;
        let status = adapter.read(&question).await.map_err(|error| {
            tracing::warn!(%order, provider = %payment.provider, %error, "the provider could not be asked about an unknown payment");
            PayError::from(Code::ReceivedUnknown)
        })?;
        let fits =
            status.order == order.as_str() && (payment.reference.is_empty() || status.reference == payment.reference);
        if fits && status.state == PaymentState::Paid { Ok(status) } else { Err(Code::ReceivedUnknown.into()) }
    }

    /// Marks such a payment as dealt with, for example because it belongs to another shop. `id` is [`UnknownPayment::id`].
    pub async fn settle_unknown(&self, id: &str, note: &str, by: &OpsVisit) -> Result<(), PayError> {
        let (id, note, by) = (id.to_owned(), sentence(note)?, by.clone());
        self.store
            .write(move |tx| {
                let payment = unknown(tx, Some(&id))?.into_iter().next().ok_or(PayError::NotFound)?;
                let mark = json!({"id": id, "by": by.operator.name}).to_string();
                put(tx, &payment.order, payment.provider, SETTLED, &mark)?;
                let entry = Entry {
                    before: Some(json!({
                        "provider": payment.provider.as_str(), "reference": payment.reference, "order": payment.order,
                    })),
                    note: Some(keep_note(tx, None, &note)?),
                    ..entry(&by, "unknown_payment.settled", ("payment", &id))
                };
                Ok(audit(tx, &entry)?)
            })
            .await
    }
}

/// The order number in the messages about this payment.
fn order_of(c: &Conn, id: &str) -> Result<OrderId, PayError> {
    let sql = "SELECT order_id FROM order_payloads WHERE kind = ?1 AND body ->> '$.id' = ?2 LIMIT 1";
    let order: Option<String> = c.prepare_cached(sql)?.query_row((UNKNOWN, id), |r| r.get(0)).optional()?;
    order.and_then(|order| order.parse().ok()).ok_or(PayError::NotFound)
}

fn unknown(c: &Conn, only: Option<&str>) -> Result<Vec<UnknownPayment>, StoreError> {
    // The newest message about money speaks for the payment. It is settled, too, when an order has its number by now.
    let sql =
        "SELECT p.order_id, p.provider, max(p.id), p.at, p.body, p.body ->> '$.id' AS payment FROM order_payloads p
               WHERE p.kind = 'unknown' AND p.body ->> '$.money' = 1 AND (?1 IS NULL OR p.body ->> '$.id' = ?1)
                 AND NOT EXISTS (SELECT 1 FROM orders o WHERE o.id = p.order_id AND
                                 (o.provider_ref = p.body ->> '$.reference' OR p.body ->> '$.reference' = ''))
               GROUP BY payment
               HAVING payment NOT IN (SELECT s.body ->> '$.id' FROM order_payloads s WHERE s.kind = 'settled')
               ORDER BY 3 DESC LIMIT 200";
    let mut statement = c.prepare_cached(sql)?;
    let rows = statement.query_map([only], |r| {
        let (order, body): (String, String) = (r.get(0)?, r.get(4)?);
        let body: Value = serde_json::from_str(&body).unwrap_or_default();
        let text = |name: &str| body[name].as_str().unwrap_or_default().to_owned();
        Ok(UnknownPayment {
            id: r.get(5)?,
            is_ours: order.parse::<OrderId>().is_ok(),
            order,
            provider: r.get(1)?,
            reference: text("reference"),
            amount: body["amount"].as_i64(),
            word: text("status"),
            contact: text("contact"),
            at: r.get(3)?,
        })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Makes the lost order again and credits it at once.
fn assign(
    tx: &Tx,
    id: OrderId,
    (provider, mode, version): (PayProvider, PayMode, Option<i64>),
    customer: Id<Usr>,
    status: &ProviderStatus,
    by: &OpsVisit,
    note: &str,
) -> Result<(), PayError> {
    if Order::find(tx, id)?.is_some() {
        return Err(Code::OrderChanged.into());
    }
    let sql = "SELECT id, state FROM users WHERE public_id = ?1";
    let found: Option<(UserId, AccountState)> =
        tx.prepare_cached(sql)?.query_row([customer], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
    let Some((user, state)) = found else { return Err(PayError::NotFound) };
    if state == AccountState::Erased {
        return Err(Code::AccountErased.into());
    }
    let paid = status.amount.ok_or(Code::ReceivedUnknown)?;
    let method = if provider == PayProvider::Oxapay { PayMethod::Crypto } else { PayMethod::Bank };
    tx.prepare_cached(
        "INSERT INTO orders (id, user_id, method, provider, provider_mode, rupiah, state, provider_ref, signature_version,
                             provider_state, fee, created_at, updated_at, expires_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?12, ?12)",
    )?
    .execute(rusqlite::params![
        id,
        user,
        method,
        provider,
        mode,
        paid,
        Word(OrderState::NeedsReview),
        status.reference,
        version,
        status.word,
        status.fee,
        tx.now(),
    ])?;
    let actor = by.operator.actor();
    let how = "Made again from what the provider knows.";
    event(tx, id, None, Some(OrderState::NeedsReview), &actor, how)?;
    let mut order = Order::need(tx, id)?;
    arrived::note(tx, &mut order, status)?;
    // Of a crypto payment only what really came in.
    let arrived = Micros::rupiah(order.arrived().ok_or(Code::ReceivedUnknown)?.min(paid));
    let note_id = keep_note(tx, Some(user), note)?;
    let text = format!("Given to this account: {note}");
    add_credit(tx, &mut order, arrived, By::Operator, &actor, &actor, &text)?;
    let after = json!({"state": order.state.as_str(), "customer": customer});
    let entry = Entry {
        after: Some(after),
        amount: Some(arrived),
        note: Some(note_id),
        ..entry(by, "order.assigned", ("order", id.as_str()))
    };
    Ok(audit(tx, &entry)?)
}
