//! Payments of a customer (PAR-084, 087, 090). Starting and checking one belongs to `blance-pay`; this only reads.

use blance_accounts::Customer;
use blance_common::{Ms, OrderId, UserId};
use blance_money::Micros;
use blance_shapes::OrderState;
use blance_store::names::{PayMethod, PayProvider, Word};
use blance_store::{Conn, StoreError};
use rusqlite::{OptionalExtension as _, Row, params_from_iter};
use serde::Serialize;

use crate::cursor::MOST_ROWS;
use crate::sql::Where;
use crate::{Cursor, Part};

/// A payment as its owner sees it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Payment {
    pub id: OrderId,
    #[serde(serialize_with = "state")]
    pub state: OrderState,
    /// Only a part of it was taken back.
    pub partly: bool,
    /// It reached the provider. A failed one that did not "could not be started", the others "did not go through".
    pub started: bool,
    /// Whole rupiah, what the customer pays.
    pub amount_idr: i64,
    pub method: PayMethod,
    pub provider: PayProvider,
    /// The provider's name for the way to pay, `QRIS2` or `BCAVA`. Names for people are in `blance-pay`.
    pub channel: Option<String>,
    pub started_at: Ms,
    /// While it waits: until then it can be paid.
    pub expires_at: Ms,
    pub credited_at: Option<Ms>,
    pub credited_idr_micro: Micros,
    pub taken_back_idr_micro: Micros,
    /// The content of the QR code.
    pub qr_text: Option<String>,
    /// The number of the account to pay to.
    pub pay_code: Option<String>,
    /// The provider's page.
    pub checkout_url: Option<String>,
}

fn state<S: serde::Serializer>(state: &OrderState, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_str(state.as_str())
}

pub(crate) const COLUMNS: &str = "o.id, o.state, o.credited, o.taken_back, o.provider_ref IS NOT NULL, o.rupiah, o.method, \
     o.provider, o.channel, o.created_at, o.expires_at, o.credited_at, o.qr_text, o.pay_code, o.checkout_url";

pub(crate) fn read(r: &Row<'_>) -> rusqlite::Result<Payment> {
    let (credited, taken_back): (Micros, Micros) = (r.get(2)?, r.get(3)?);
    let state = r.get::<_, Word<OrderState>>(1)?.0;
    Ok(Payment {
        id: r.get(0)?,
        state,
        partly: state == OrderState::Reversed && taken_back < credited,
        started: r.get(4)?,
        amount_idr: r.get(5)?,
        method: r.get(6)?,
        provider: r.get(7)?,
        channel: r.get(8)?,
        started_at: r.get(9)?,
        expires_at: r.get(10)?,
        credited_at: r.get(11)?,
        credited_idr_micro: credited,
        taken_back_idr_micro: taken_back,
        qr_text: r.get(12)?,
        pay_code: r.get(13)?,
        checkout_url: r.get(14)?,
    })
}

/// The payments of a customer, the newest first.
pub fn payments(c: &Conn, who: &Customer, after: Option<&Cursor>, limit: usize) -> Result<Part<Payment>, StoreError> {
    of_user(c, who.user, after, limit)
}

pub(crate) fn of_user(
    c: &Conn,
    user: UserId,
    after: Option<&Cursor>,
    limit: usize,
) -> Result<Part<Payment>, StoreError> {
    let limit = limit.clamp(1, MOST_ROWS);
    let mut conditions = Where::default();
    conditions.and("o.user_id = ?", user);
    if let Some(after) = after {
        conditions.and("(o.created_at, o.id) < (?, ?)", after.at).add(&after.tie);
    }
    conditions.add(limit + 1);
    let sql =
        format!("SELECT {COLUMNS} FROM orders o {} ORDER BY o.created_at DESC, o.id DESC LIMIT ?", conditions.text());
    let mut statement = c.prepare_cached(&sql)?;
    let rows = statement.query_map(params_from_iter(conditions.values()), read)?.collect::<Result<_, _>>()?;
    Ok(Part::cut(rows, limit, |payment: &Payment| Cursor::new(payment.started_at, payment.id.as_str())))
}

/// One payment. Somebody else's is not found (PAR-089).
pub fn payment(c: &Conn, who: &Customer, id: OrderId) -> Result<Payment, StoreError> {
    let sql = format!("SELECT {COLUMNS} FROM orders o WHERE o.id = ?1 AND o.user_id = ?2");
    c.prepare_cached(&sql)?.query_row((id, who.user), read).optional()?.ok_or(StoreError::NotFound("the payment"))
}

/// Payments that wait for money or for a decision, the newest first.
pub(crate) fn open(c: &Conn, user: UserId) -> Result<Vec<Payment>, StoreError> {
    let sql = format!(
        "SELECT {COLUMNS} FROM orders o WHERE o.user_id = ?1 AND o.state IN ('created', 'pending', 'needs_review')
         ORDER BY o.created_at DESC, o.id DESC LIMIT 20"
    );
    let mut statement = c.prepare_cached(&sql)?;
    let rows = statement.query_map([user], read)?.collect::<Result<_, _>>()?;
    Ok(rows)
}
