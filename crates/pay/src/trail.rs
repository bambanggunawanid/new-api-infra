//! What is written down about an order: its trail, the provider's messages, and the notices.

use blance_common::{Ms, OrderId};
use blance_shapes::{Notice, OrderState};
use blance_store::names::{PayProvider, Word};
use blance_store::outbox::{self, To};
use blance_store::{Conn, StoreError, Tx};
use rusqlite::params;
use serde_json::Value;

use crate::mask;

/// Messages kept for one order. A provider that repeats itself for days must not fill the disk.
const MOST_PAYLOADS: i64 = 100;

/// One line of an order's trail, oldest first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OrderEvent {
    pub at: Ms,
    /// `None`: the order was made.
    pub from: Option<OrderState>,
    /// `None`: only something was noted, the order stayed as it was.
    pub to: Option<OrderState>,
    /// `customer`, `payment:tripay`, `operator:rina`, `system`
    pub actor: String,
    pub note: String,
}

pub(crate) fn event(
    tx: &Tx,
    id: OrderId,
    from: Option<OrderState>,
    to: Option<OrderState>,
    actor: &str,
    note: &str,
) -> Result<(), StoreError> {
    let note: String = note.chars().take(1_000).collect();
    tx.prepare_cached(
        "INSERT INTO order_events (order_id, at, from_state, to_state, actor, note) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
    )?
    .execute((id, tx.now(), from.map(Word), to.map(Word), actor, note))?;
    Ok(())
}

pub(crate) fn events(c: &Conn, id: OrderId) -> Result<Vec<OrderEvent>, StoreError> {
    let sql =
        "SELECT at, from_state, to_state, actor, note FROM order_events WHERE order_id = ?1 ORDER BY id LIMIT 1000";
    let state = |word: Option<Word<OrderState>>| word.map(|w| w.0);
    let mut statement = c.prepare_cached(sql)?;
    let rows = statement.query_map([id], |r| {
        let (from, to) = (state(r.get(1)?), state(r.get(2)?));
        Ok(OrderEvent { at: r.get(0)?, from, to, actor: r.get(3)?, note: r.get(4)? })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// What became of a message that was to be kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kept {
    New,
    /// The same message is there already.
    Known,
    /// There are too many messages under this number; this one was not kept.
    Full,
}

/// Keeps a message of a provider, masked. `order` may be a number we do not know.
pub(crate) fn keep(
    tx: &Tx,
    order: &str,
    provider: PayProvider,
    kind: &str,
    message: &Value,
) -> Result<Kept, StoreError> {
    let (order, body) = (stored_number(order), mask::stored(message));
    let (is_known, count): (bool, i64) = tx
        .prepare_cached(
            "SELECT EXISTS (SELECT 1 FROM order_payloads WHERE order_id = ?1 AND provider = ?2 AND kind = ?3 AND body = ?4),
                    (SELECT count(*) FROM order_payloads WHERE order_id = ?1)",
        )?
        .query_row(params![order, provider, kind, body], |r| Ok((r.get(0)?, r.get(1)?)))?;
    if is_known {
        return Ok(Kept::Known);
    }
    if count >= MOST_PAYLOADS {
        return Ok(Kept::Full);
    }
    put(tx, &order, provider, kind, &body)?;
    Ok(Kept::New)
}

/// Writes a message without asking how many there are.
pub(crate) fn put(tx: &Tx, order: &str, provider: PayProvider, kind: &str, body: &str) -> Result<(), StoreError> {
    tx.prepare_cached("INSERT INTO order_payloads (order_id, provider, at, kind, body) VALUES (?1, ?2, ?3, ?4, ?5)")?
        .execute(params![order, provider, tx.now(), kind, body])?;
    Ok(())
}

/// An order number as it is stored, whoever wrote it: ours stay as they are, anything else loses what looks like a person.
pub(crate) fn stored_number(order: &str) -> String {
    mask::scrub(order).chars().filter(|c| !c.is_control()).take(100).collect()
}

/// Queues a notice. One that cannot be written, for example because an address does not open, never stops the money.
pub(crate) fn tell(tx: &Tx, to: To<'_>, notice: &Notice, dedupe: &str) {
    if let Err(error) | Ok(Err(error)) = tx.attempt(|tx| outbox::push(tx, to, notice, dedupe)) {
        tracing::error!(kind = notice.kind().as_str(), %error, "a notice could not be queued");
    }
}
