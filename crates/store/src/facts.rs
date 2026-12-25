//! Balance, keys, requests and payments of one customer in the shapes that clients see. The ledger puts them into live
//! events, and pages and the account API read them here too, so that both show the same.

use blance_common::{Id, Key as KeyRef, KeyId, OrderId, PriceId, Req, RequestId, UserId};
use blance_money::Price;
use blance_shapes::{Balance, Key, MadeBy, OrderState, RequestRow};
use rusqlite::{OptionalExtension as _, Row};

use crate::ledger::key::{MONEY, read_money};
use crate::names::Word;
use crate::rows::{self, PRICE, count};
use crate::{Conn, StoreError};

/// Everything a live view starts from, read in one moment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Facts {
    pub balance: Balance,
    /// Every key that is not deleted, newest first.
    pub keys: Vec<Key>,
    /// Newest first.
    pub running: Vec<RequestRow>,
    /// Payments that wait for money or for a decision.
    pub payments: Vec<Payment>,
}

/// A payment, as far as a live view needs it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Payment {
    pub id: OrderId,
    pub state: OrderState,
    /// Whole rupiah.
    pub rupiah: i64,
}

impl Payment {
    /// Whether something can still happen to it by itself.
    pub const fn is_open(&self) -> bool {
        matches!(self.state, OrderState::Created | OrderState::Pending | OrderState::NeedsReview)
    }
}

/// Reads all of it.
pub fn of(c: &Conn, user: UserId) -> Result<Facts, StoreError> {
    Ok(Facts {
        balance: balance(c, user)?,
        keys: keys(c, user)?,
        running: running(c, user)?,
        payments: open_payments(c, user)?,
    })
}

pub fn balance(c: &Conn, user: UserId) -> Result<Balance, StoreError> {
    let sql = "SELECT balance, held, (SELECT count(*) FROM holds WHERE user_id = ?1) FROM wallets WHERE user_id = ?1";
    c.prepare_cached(sql)?
        .query_row([user], |r| {
            let (balance, held) = (r.get(0)?, r.get(1)?);
            Ok(Balance {
                balance_idr_micro: balance,
                held_idr_micro: held,
                free_idr_micro: balance - held,
                running_requests: r.get(2)?,
            })
        })
        .optional()?
        .ok_or(StoreError::NotFound("the wallet"))
}

const KEY: &str =
    "k.public_id, k.name, k.kind, k.tile, k.shown_prefix, k.shown_last4, k.models, k.ip_nets, k.version, \
     k.expires_at, k.last_used_at, k.created_at,
     coalesce((SELECT public_id FROM devices WHERE id = k.device_id),
              (SELECT public_id FROM personal_tokens WHERE id = k.token_id)),
     nullif(coalesce((SELECT name FROM devices WHERE id = k.device_id),
                     (SELECT name FROM personal_tokens WHERE id = k.token_id)), 'erased')";

fn read_key(c: &Conn, row: &Row<'_>) -> rusqlite::Result<Key> {
    let money = read_money(c, row, 14, c.now())?;
    let list = |column: usize| -> rusqlite::Result<Option<Vec<String>>> {
        let json: Option<String> = row.get(column)?;
        Ok(json.map(|json| serde_json::from_str(&json).unwrap_or_default()))
    };
    let name = row.get(13)?;
    let made_by = row.get::<_, Option<String>>(12)?.map(|id| MadeBy { id, name });
    Ok(Key {
        id: row.get(0)?,
        name: row.get(1)?,
        kind: row.get::<_, Word<_>>(2)?.0,
        tile: row.get(3)?,
        prefix: row.get(4)?,
        last4: row.get(5)?,
        state: money.state,
        cap_idr_micro: money.cap,
        cap_period: money.period,
        spent_idr_micro: money.spent,
        held_idr_micro: money.held,
        left_idr_micro: money.left,
        period_started_at: money.period_start,
        period_ends_at: money.period_end,
        models: list(6)?,
        addresses: list(7)?,
        expires_at: row.get(9)?,
        last_used_at: row.get(10)?,
        created_at: row.get(11)?,
        made_by,
        version: row.get(8)?,
    })
}

/// One key, without its secret.
pub fn key(c: &Conn, key: KeyId) -> Result<Key, StoreError> {
    let sql = format!("SELECT {KEY}, {MONEY} FROM api_keys k WHERE k.id = ?1");
    c.prepare_cached(&sql)?.query_row([key], |r| read_key(c, r)).optional()?.ok_or(StoreError::NotFound("the key"))
}

/// Every key of a customer that is not deleted, newest first.
pub fn keys(c: &Conn, user: UserId) -> Result<Vec<Key>, StoreError> {
    let sql = format!(
        "SELECT {KEY}, {MONEY} FROM api_keys k WHERE k.user_id = ?1 AND k.state <> 'deleted' ORDER BY k.id DESC"
    );
    let mut statement = c.prepare_cached(&sql)?;
    let keys = statement.query_map([user], |r| read_key(c, r))?.collect::<Result<_, _>>()?;
    Ok(keys)
}

/// Reads a row of `requests r` for [`read_request`], up to its joins. The next column of a query that adds some is 18.
pub const REQUEST_COLUMNS: &str =
    "r.public_id, r.started_at, k.public_id, k.name, m.slug, r.endpoint, r.streamed, r.state,
            r.http_status, r.error_code, r.tokens_plain + r.tokens_write_5m + r.tokens_write_1h + r.tokens_read,
            r.tokens_read, r.tokens_out, r.cost, r.hold_last, r.first_byte_at, r.ended_at, r.estimated";

/// What [`REQUEST_COLUMNS`] needs beside `requests r`.
pub const REQUEST_JOINS: &str = "JOIN api_keys k ON k.id = r.key_id JOIN models m ON m.id = r.model_id";

/// A request of `requests r` that ended and brought nothing: it failed, was lost with a server of ours, or ended free with
/// an error code, like an input that was larger than its hold. `usage_hours.failed` counts these.
pub const BROUGHT_NOTHING: &str =
    "(r.state IN ('failed', 'lost') OR (r.state <> 'ok' AND r.error_code IS NOT NULL AND r.cost = 0))";

/// Reads the columns of [`REQUEST_COLUMNS`], the first of the row.
pub fn read_request(r: &Row<'_>) -> rusqlite::Result<RequestRow> {
    let started: blance_common::Ms = r.get(1)?;
    let since = |at: Option<blance_common::Ms>| at.map(|at| (at.get() - started.get()).max(0));
    let state = r.get::<_, Word<blance_shapes::RequestState>>(7)?.0;
    let held = r.get(14)?;
    Ok(RequestRow {
        id: r.get(0)?,
        at: started,
        key_id: r.get(2)?,
        key_name: r.get(3)?,
        model: r.get(4)?,
        endpoint: r.get::<_, Word<_>>(5)?.0,
        streamed: r.get(6)?,
        state,
        http_status: r.get(8)?,
        error_code: r.get(9)?,
        input_tokens: count(r, 10)?,
        cached_tokens: count(r, 11)?,
        output_tokens: count(r, 12)?,
        cost_idr_micro: if state == blance_shapes::RequestState::Running { held } else { r.get(13)? },
        held_idr_micro: held,
        first_token_ms: since(r.get(15)?),
        total_ms: since(r.get(16)?),
        estimated: r.get(17)?,
    })
}

/// One request by its row number.
pub fn request(c: &Conn, id: RequestId) -> Result<RequestRow, StoreError> {
    c.prepare_cached(&format!("SELECT {REQUEST_COLUMNS} FROM requests r {REQUEST_JOINS} WHERE r.id = ?1"))?
        .query_row([id], read_request)
        .optional()?
        .ok_or(StoreError::NotFound("the request"))
}

/// One request of a customer by the id that people see.
pub fn request_of(c: &Conn, user: UserId, id: Id<Req>) -> Result<Option<RequestRow>, StoreError> {
    let sql =
        format!("SELECT {REQUEST_COLUMNS} FROM requests r {REQUEST_JOINS} WHERE r.public_id = ?1 AND r.user_id = ?2");
    Ok(c.prepare_cached(&sql)?.query_row((id, user), read_request).optional()?)
}

/// The requests that run now, newest first.
pub fn running(c: &Conn, user: UserId) -> Result<Vec<RequestRow>, StoreError> {
    let sql = format!(
        "SELECT {REQUEST_COLUMNS} FROM requests r {REQUEST_JOINS}
         WHERE r.user_id = ?1 AND r.state = 'running' ORDER BY r.id DESC"
    );
    let mut statement = c.prepare_cached(&sql)?;
    let rows = statement.query_map([user], read_request)?.collect::<Result<_, _>>()?;
    Ok(rows)
}

/// A row of `prices`. Requests keep the number of the one they started with, so a receipt is always exact.
pub fn price(c: &Conn, id: PriceId) -> Result<Price, StoreError> {
    let sql = format!("SELECT {PRICE} FROM prices p WHERE p.id = ?1");
    c.prepare_cached(&sql)?.query_row([id], |r| rows::price(r, 0)).optional()?.ok_or(StoreError::NotFound("the price"))
}

fn read_payment(r: &Row<'_>) -> rusqlite::Result<Payment> {
    Ok(Payment { id: r.get(0)?, state: r.get::<_, Word<_>>(1)?.0, rupiah: r.get(2)? })
}

/// Payments that wait for money or for a decision, newest first.
pub fn open_payments(c: &Conn, user: UserId) -> Result<Vec<Payment>, StoreError> {
    let sql = "SELECT id, state, rupiah FROM orders
               WHERE user_id = ?1 AND state IN ('created', 'pending', 'needs_review') ORDER BY created_at DESC, id";
    let mut statement = c.prepare_cached(sql)?;
    let rows = statement.query_map([user], read_payment)?.collect::<Result<_, _>>()?;
    Ok(rows)
}

pub(crate) fn payment(c: &Conn, id: OrderId) -> Result<Option<Payment>, StoreError> {
    let sql = "SELECT id, state, rupiah FROM orders WHERE id = ?1";
    Ok(c.prepare_cached(sql)?.query_row([id], read_payment).optional()?)
}

/// What a live event tells about a key: its state, its name and its limits. What it spent changes with every request, and
/// the requests tell that themselves.
pub(crate) fn quiet(key: Key) -> Key {
    let none = blance_money::Micros::ZERO;
    Key {
        last_used_at: None,
        spent_idr_micro: none,
        held_idr_micro: none,
        left_idr_micro: none,
        period_started_at: blance_common::Ms::new(0),
        period_ends_at: None,
        ..key
    }
}

pub(crate) fn key_ref(key: &Key) -> Id<KeyRef> {
    key.id
}
