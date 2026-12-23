use blance_accounts::Operator;
use blance_common::{Ms, OrderId, UserId};
use blance_money::Micros;
use blance_shapes::OrderState;
use blance_store::names::{PayMode, PayProvider};
use blance_store::{Conn, StoreError};
use rusqlite::{OptionalExtension as _, Row, params_from_iter};
use serde::Serialize;
use serde_json::Value;

use super::{find_customer, last_days};
use crate::cursor::MOST_ROWS;
use crate::days::Span;
use crate::payments::{self, Payment};
use crate::sql::{Where, count, sum};
use crate::{Cursor, Part, Who};

/// Payments of a period (PAR-122).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Money {
    pub days: i64,
    /// Orders that were started.
    pub started: u64,
    pub credited: u64,
    /// Credit from payments, by the time of the credit.
    pub came_in_idr_micro: Micros,
    pub fees_idr_micro: Micros,
    pub taken_back_idr_micro: Micros,
}

/// What payments did to balances in a time, by the ledger.
pub(super) struct Paid {
    credited: u64,
    pub came_in: Micros,
    /// What the providers kept, as far as they say so.
    pub fees: Micros,
    pub taken_back: Micros,
}

pub(super) fn paid(c: &Conn, span: Span) -> Result<Paid, StoreError> {
    let sql = "SELECT count(*) FILTER (WHERE l.kind = 'topup'), sum(l.amount) FILTER (WHERE l.kind = 'topup'),
                      sum(o.fee) FILTER (WHERE l.kind = 'topup'), sum(l.amount) FILTER (WHERE l.kind = 'reversal')
               FROM ledger l LEFT JOIN orders o ON l.kind = 'topup' AND o.id = l.ref
               WHERE l.at >= ?1 AND l.at < ?2";
    Ok(c.prepare_cached(sql)?.query_row((span.from, span.to), |r| {
        Ok(Paid {
            credited: count(r, 0)?,
            came_in: sum(r, 1)?,
            fees: sum(r, 2)?,
            taken_back: Micros::ZERO - sum(r, 3)?,
        })
    })?)
}

/// Money in for today, 7 and 30 days.
pub fn money(c: &Conn, _: &Operator) -> Result<[Money; 3], StoreError> {
    let of = |days: i64| -> Result<Money, StoreError> {
        let span = last_days(c.now(), days);
        let sql = "SELECT count(*) FROM orders WHERE created_at >= ?1 AND created_at < ?2";
        let started = c.prepare_cached(sql)?.query_row((span.from, span.to), |r| count(r, 0))?;
        let paid = paid(c, span)?;
        Ok(Money {
            days,
            started,
            credited: paid.credited,
            came_in_idr_micro: paid.came_in,
            fees_idr_micro: paid.fees,
            taken_back_idr_micro: paid.taken_back,
        })
    };
    Ok([of(1)?, of(7)?, of(30)?])
}

/// What the address of the page asks for (PAR-126).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OrderFilter {
    pub state: Option<OrderState>,
    /// Only those with an alert.
    pub alert: bool,
    pub provider: Option<PayProvider>,
    /// A payment number, the provider's reference, or a customer: id, name or complete address.
    pub text: String,
}

/// A payment in the operators' list.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct OrderRow {
    #[serde(flatten)]
    pub payment: Payment,
    pub customer: Who,
    pub provider_ref: Option<String>,
    /// Why somebody has to decide.
    pub review_reason: Option<String>,
    pub alert: Option<String>,
    /// What arrived, in whole rupiah, when it is known.
    pub received_idr: Option<i64>,
}

const COLUMNS: &str = "u.public_id, u.username, o.provider_ref, o.review_reason, o.alert, o.received";

fn read(r: &Row<'_>) -> rusqlite::Result<OrderRow> {
    const AT: usize = 15;
    let received: Option<String> = r.get(AT + 5)?;
    Ok(OrderRow {
        payment: payments::read(r)?,
        customer: Who { id: r.get(AT)?, name: r.get(AT + 1)? },
        provider_ref: r.get(AT + 2)?,
        review_reason: r.get(AT + 3)?,
        alert: r.get(AT + 4)?,
        received_idr: received.as_deref().and_then(|text| {
            let facts: Value = serde_json::from_str(text).ok()?;
            facts["rupiah"].as_i64()
        }),
    })
}

/// Payments of all customers, the newest first.
pub fn orders(
    c: &Conn,
    _: &Operator,
    filter: &OrderFilter,
    after: Option<&Cursor>,
    limit: usize,
) -> Result<Part<OrderRow>, StoreError> {
    let limit = limit.clamp(1, MOST_ROWS);
    let mut conditions = Where::default();
    let text = filter.text.trim();
    // The narrowest condition decides where the rows are read.
    let mut index = "INDEXED BY orders_time";
    if !text.is_empty() {
        if let Ok(id) = text.to_uppercase().parse::<OrderId>() {
            conditions.and("o.id = ?", id.as_str());
            index = "";
        } else if let Some(user) = find_customer(c, text)? {
            conditions.and("o.user_id = ?", user);
            index = "INDEXED BY orders_user";
        } else {
            conditions.fixed("o.provider IN ('tripay', 'duitku', 'oxapay')").and("o.provider_ref = ?", text);
            index = "INDEXED BY orders_provider_ref";
        }
    } else if filter.alert {
        index = "INDEXED BY orders_alert";
    } else if filter.state.is_some_and(|state| !matches!(state, OrderState::Credited | OrderState::Expired)) {
        index = "INDEXED BY orders_state";
    }
    if filter.alert {
        conditions.fixed("o.alert IS NOT NULL");
    }
    conditions.maybe("o.state = ?", filter.state.map(OrderState::as_str));
    conditions.maybe("o.provider = ?", filter.provider.map(PayProvider::as_str));
    // Also without a place: then the index by time is read from its end.
    conditions.and("o.created_at <= ?", after.map_or(Ms::new(i64::MAX), |after| after.at));
    if let Some(after) = after {
        conditions.and("(o.created_at, o.id) < (?, ?)", after.at).add(&after.tie);
    }
    conditions.add(limit + 1);
    let sql = format!(
        "SELECT {}, {COLUMNS} FROM orders o {index} JOIN users u ON u.id = o.user_id {}
         ORDER BY o.created_at DESC, o.id DESC LIMIT ?",
        payments::COLUMNS,
        conditions.text()
    );
    let mut statement = c.prepare_cached(&sql)?;
    let rows = statement.query_map(params_from_iter(conditions.values()), read)?.collect::<Result<_, _>>()?;
    Ok(Part::cut(rows, limit, |row: &OrderRow| Cursor::new(row.payment.started_at, row.payment.id.as_str())))
}

/// More about one payment (PAR-127).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct OrderPage {
    #[serde(flatten)]
    pub row: OrderRow,
    #[serde(flatten)]
    pub facts: OrderFacts,
    /// Everything that happened, the oldest first.
    pub trail: Vec<Trail>,
    /// What the provider sent, with secrets and personal data masked, the oldest first.
    pub messages: Vec<StoredMessage>,
    /// Rows of the ledger that this payment made.
    pub ledger: Vec<super::LedgerRow>,
    pub balance_idr_micro: Micros,
    pub free_idr_micro: Micros,
    /// Credit added by hand since the payment began: it may be this one already (40-payments.md 13).
    pub by_hand: Vec<super::LedgerRow>,
}

/// The parts of a payment that only operators see.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct OrderFacts {
    pub sandbox: bool,
    pub provider_state: Option<String>,
    pub fee_idr_micro: Option<Micros>,
    pub updated_at: Ms,
    /// The last time the provider was asked, and how often.
    pub checked_at: Option<Ms>,
    pub checks: u32,
    pub last_error: Option<String>,
    /// What the provider said about the money, as it is stored.
    pub received: Option<Value>,
    pub country: Option<String>,
    pub notice_version: Option<String>,
    /// The ledger row it was closed with, because somebody had added the credit by hand.
    pub linked_ledger_id: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Trail {
    pub at: Ms,
    pub from: Option<String>,
    pub to: Option<String>,
    pub actor: String,
    pub note: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct StoredMessage {
    pub at: Ms,
    pub provider: String,
    pub kind: String,
    pub body: String,
}

/// One payment with its trail.
pub fn order(c: &Conn, _: &Operator, id: OrderId) -> Result<OrderPage, StoreError> {
    let sql = format!(
        "SELECT {}, {COLUMNS}, o.provider_mode, o.provider_state, o.fee, o.updated_at, o.checked_at, o.checks,
                o.last_error, o.country, o.notice_version, o.linked_ledger_id, o.user_id, w.balance, w.held
         FROM orders o JOIN users u ON u.id = o.user_id JOIN wallets w ON w.user_id = o.user_id WHERE o.id = ?1",
        payments::COLUMNS
    );
    type More = (OrderRow, OrderFacts, UserId, Micros, Micros);
    let found: Option<More> = c
        .prepare_cached(&sql)?
        .query_row([id], |r| {
            const AT: usize = 21;
            let received: Option<String> = r.get(AT - 1)?;
            let facts = OrderFacts {
                sandbox: r.get::<_, PayMode>(AT)? == PayMode::Sandbox,
                provider_state: r.get(AT + 1)?,
                fee_idr_micro: r.get(AT + 2)?,
                updated_at: r.get(AT + 3)?,
                checked_at: r.get(AT + 4)?,
                checks: r.get(AT + 5)?,
                last_error: r.get(AT + 6)?,
                received: received.and_then(|text| serde_json::from_str(&text).ok()),
                country: r.get(AT + 7)?,
                notice_version: r.get(AT + 8)?,
                linked_ledger_id: r.get(AT + 9)?,
            };
            Ok((read(r)?, facts, r.get(AT + 10)?, r.get(AT + 11)?, r.get(AT + 12)?))
        })
        .optional()?;
    let (row, facts, user, balance, held) = found.ok_or(StoreError::NotFound("the payment"))?;
    let trail = c
        .prepare_cached(
            "SELECT at, from_state, to_state, actor, note FROM order_events WHERE order_id = ?1 ORDER BY id LIMIT 500",
        )?
        .query_map([id], |r| {
            Ok(Trail { at: r.get(0)?, from: r.get(1)?, to: r.get(2)?, actor: r.get(3)?, note: r.get(4)? })
        })?
        .collect::<Result<_, _>>()?;
    let messages = c
        .prepare_cached(
            "SELECT at, provider, kind, body FROM order_payloads WHERE order_id = ?1 ORDER BY id LIMIT 200",
        )?
        .query_map([id], |r| {
            Ok(StoredMessage { at: r.get(0)?, provider: r.get(1)?, kind: r.get(2)?, body: r.get(3)? })
        })?
        .collect::<Result<_, _>>()?;
    let mine = super::journal::since(c, user, row.payment.started_at)?;
    let is_this = |entry: &super::LedgerRow| entry.order_id == Some(id);
    Ok(OrderPage {
        ledger: mine.iter().filter(|entry| is_this(entry)).cloned().collect(),
        by_hand: mine.into_iter().filter(|entry| entry.kind == blance_store::names::LedgerKind::Add).collect(),
        row,
        facts,
        trail,
        messages,
        balance_idr_micro: balance,
        free_idr_micro: balance - held,
    })
}

/// Money at a provider for an order that this database does not know (40-payments.md 6 and 15).
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct UnknownPayment {
    /// The order number the provider names. It may belong to another shop with the same merchant account.
    pub order: String,
    pub provider: String,
    /// The provider's own number.
    pub reference: String,
    pub amount_idr: Option<i64>,
    /// The provider's word for its state.
    pub provider_state: String,
    /// Masked, when the provider's list has it.
    pub contact: String,
    pub at: Ms,
    /// It has the form of one of our numbers, so it can be given to a customer.
    pub is_ours: bool,
}

/// Payments without an order that nobody has settled, the newest first. `blance-pay` writes the marks: a stored message of
/// the kind `unknown`, and one of the kind `settled` when an operator has dealt with it.
pub fn unknown(c: &Conn, _: &Operator) -> Result<Vec<UnknownPayment>, StoreError> {
    unknown_ones(c)
}

pub(super) fn unknown_ones(c: &Conn) -> Result<Vec<UnknownPayment>, StoreError> {
    let sql = "SELECT p.order_id, p.provider, max(p.id), p.at, p.body
               FROM order_payloads p INDEXED BY order_payloads_unknown
               WHERE p.kind = 'unknown' AND json_valid(p.body) AND json_extract(p.body, '$.money') = 1
                 AND NOT EXISTS (SELECT 1 FROM orders WHERE id = p.order_id)
                 AND NOT EXISTS (SELECT 1 FROM order_payloads s
                                 WHERE s.order_id = p.order_id AND s.provider = p.provider AND s.kind = 'settled')
               GROUP BY p.order_id, p.provider ORDER BY 3 DESC LIMIT 200";
    let mut statement = c.prepare_cached(sql)?;
    let rows = statement.query_map((), |r| {
        let (order, body): (String, String) = (r.get(0)?, r.get(4)?);
        let body: Value = serde_json::from_str(&body).unwrap_or_default();
        let text = |name: &str| body[name].as_str().unwrap_or_default().to_owned();
        Ok(UnknownPayment {
            is_ours: order.parse::<OrderId>().is_ok(),
            order,
            provider: r.get(1)?,
            reference: text("reference"),
            amount_idr: body["amount"].as_i64(),
            provider_state: text("status"),
            contact: text("contact"),
            at: r.get(3)?,
        })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Orders that wait for a decision, and those with an alert, the oldest first.
pub(super) fn to_decide(c: &Conn) -> Result<(Vec<OrderRow>, Vec<OrderRow>), StoreError> {
    let ask = |index: &str, condition: &str| -> Result<Vec<OrderRow>, StoreError> {
        let sql = format!(
            "SELECT {}, {COLUMNS} FROM orders o INDEXED BY {index} JOIN users u ON u.id = o.user_id
             WHERE {condition} ORDER BY o.created_at LIMIT 20",
            payments::COLUMNS
        );
        let mut statement = c.prepare_cached(&sql)?;
        let rows = statement.query_map((), read)?.collect::<Result<_, _>>()?;
        Ok(rows)
    };
    Ok((
        ask("orders_state", "o.state = 'needs_review'")?,
        ask("orders_alert", "o.alert IS NOT NULL AND o.state <> 'needs_review'")?,
    ))
}
