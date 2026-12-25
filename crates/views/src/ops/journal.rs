use blance_accounts::Operator;
use blance_common::{Id, Ms, OrderId, UserId, Usr};
use blance_money::Micros;
use blance_store::names::LedgerKind;
use blance_store::{Conn, StoreError};
use rusqlite::{Row, params_from_iter};
use serde::Serialize;
use serde_json::Value;

use crate::cursor::MOST_ROWS;
use crate::sql::Where;
use crate::{Cursor, Part, Who};

/// A change of a balance, with who made it and why.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct LedgerRow {
    /// Row number in `ledger`, to link an order with it.
    pub id: i64,
    pub at: Ms,
    pub customer: Who,
    pub kind: LedgerKind,
    pub amount_idr_micro: Micros,
    pub balance_after_idr_micro: Micros,
    /// `payment:tripay`, `operator:rina`, `customer`, `system`
    pub actor: String,
    pub order_id: Option<OrderId>,
    /// The operator's sentence. Empty after the customer was erased.
    pub note: Option<String>,
}

const LEDGER: &str = "SELECT l.id, l.at, u.public_id, u.username, l.kind, l.amount, l.balance_after, l.actor, l.ref,
            (SELECT text FROM notes WHERE id = l.note_id)
     FROM ledger l JOIN users u ON u.id = l.user_id";

fn read_ledger(r: &Row<'_>) -> rusqlite::Result<LedgerRow> {
    let (kind, reference): (LedgerKind, String) = (r.get(4)?, r.get(8)?);
    let of_order = matches!(kind, LedgerKind::Topup | LedgerKind::Reversal);
    Ok(LedgerRow {
        id: r.get(0)?,
        at: r.get(1)?,
        customer: Who { id: r.get(2)?, name: r.get(3)? },
        kind,
        amount_idr_micro: r.get(5)?,
        balance_after_idr_micro: r.get(6)?,
        actor: r.get(7)?,
        // A reversal is `<order>/<n>`.
        order_id: if of_order { reference.split('/').next().and_then(|id| id.parse().ok()) } else { None },
        note: r.get(9)?,
    })
}

/// Every change of a balance that is not usage, of all customers, the newest first (`/log/credit`).
pub fn ledger(c: &Conn, _: &Operator, after: Option<&Cursor>, limit: usize) -> Result<Part<LedgerRow>, StoreError> {
    ledger_part(c, None, after, limit)
}

/// The same for one customer.
pub fn ledger_of(
    c: &Conn,
    _: &Operator,
    customer: Id<Usr>,
    after: Option<&Cursor>,
    limit: usize,
) -> Result<Part<LedgerRow>, StoreError> {
    let user = super::find_customer(c, &customer.to_string())?.ok_or(StoreError::NotFound("the customer"))?;
    ledger_part(c, Some(user), after, limit)
}

pub(super) fn ledger_part(
    c: &Conn,
    user: Option<UserId>,
    after: Option<&Cursor>,
    limit: usize,
) -> Result<Part<LedgerRow>, StoreError> {
    let limit = limit.clamp(1, MOST_ROWS);
    // The table only grows, so the order of its row numbers is that of time.
    let last = after.and_then(|after| after.tie.parse().ok()).unwrap_or(i64::MAX);
    let mut conditions = Where::default();
    conditions.maybe("l.user_id = ?", user).and("l.id < ?", last).add(limit + 1);
    let order = if user.is_some() { "l.at DESC, l.id DESC" } else { "l.id DESC" };
    let sql = format!("{LEDGER} {} ORDER BY {order} LIMIT ?", conditions.text());
    let mut statement = c.prepare_cached(&sql)?;
    let rows = statement.query_map(params_from_iter(conditions.values()), read_ledger)?.collect::<Result<_, _>>()?;
    Ok(Part::cut(rows, limit, |row: &LedgerRow| Cursor::new(row.at, row.id.to_string())))
}

/// What a customer's ledger says since a moment, the newest first, at most a hundred rows.
pub(super) fn since(c: &Conn, user: UserId, at: Ms) -> Result<Vec<LedgerRow>, StoreError> {
    let sql = format!("{LEDGER} WHERE l.user_id = ?1 AND l.at >= ?2 ORDER BY l.at DESC, l.id DESC LIMIT 100");
    let mut statement = c.prepare_cached(&sql)?;
    let rows = statement.query_map((user, at), read_ledger)?.collect::<Result<_, _>>()?;
    Ok(rows)
}

/// Which lines of the operators' log.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AuditFilter {
    /// Everything about one thing: `("customer", "usr_…")`, `("order", "TU-…")`.
    pub target: Option<(String, String)>,
}

/// A line of the operators' log.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct AuditRow {
    pub id: i64,
    pub at: Ms,
    /// `operator`, `host` or `system`
    pub actor_kind: String,
    pub actor_name: String,
    pub tailnet_ip: Option<String>,
    pub tailnet_login: Option<String>,
    /// `order.credited`
    pub action: String,
    pub target_kind: String,
    pub target_id: String,
    /// What it is called now. Empty for things without a name, and for a customer who was erased.
    pub target_name: Option<String>,
    /// The customer it belongs to, for a link: the owner of a key.
    pub target_customer: Option<Id<Usr>>,
    pub before: Option<Value>,
    pub after: Option<Value>,
    pub amount_idr_micro: Option<Micros>,
    pub note: Option<String>,
}

/// The operators' log, the newest line first. Whether its chain is whole says
/// [`verify_audit`](blance_accounts::verify_audit), which reads all of it.
pub fn audit(
    c: &Conn,
    _: &Operator,
    filter: &AuditFilter,
    after: Option<&Cursor>,
    limit: usize,
) -> Result<Part<AuditRow>, StoreError> {
    let limit = limit.clamp(1, MOST_ROWS);
    let last = after.and_then(|after| after.tie.parse().ok()).unwrap_or(i64::MAX);
    let mut conditions = Where::default();
    if let Some((kind, id)) = &filter.target {
        conditions.and("a.target_kind = ?", kind).and("a.target_id = ?", id);
    }
    conditions.and("a.id < ?", last).add(limit + 1);
    let order = if filter.target.is_some() { "a.at DESC, a.id DESC" } else { "a.id DESC" };
    let sql = format!(
        "SELECT a.id, a.at, a.actor_kind, a.actor_name, a.tailnet_ip, a.tailnet_login, a.action, a.target_kind,
                a.target_id, a.before_json, a.after_json, a.amount, (SELECT text FROM notes WHERE id = a.note_id),
                CASE a.target_kind
                    WHEN 'customer' THEN (SELECT username FROM users WHERE public_id = a.target_id AND state <> 'erased')
                    WHEN 'key' THEN (SELECT name FROM api_keys WHERE public_id = a.target_id)
                    WHEN 'provider' THEN (SELECT name FROM providers WHERE id = CAST(a.target_id AS INTEGER))
                    WHEN 'privacy_request' THEN (SELECT u.username FROM privacy_requests p JOIN users u ON u.id = p.user_id
                                                 WHERE p.id = CAST(a.target_id AS INTEGER) AND u.state <> 'erased')
                    WHEN 'switch' THEN (SELECT username FROM users
                                        WHERE public_id = substr(a.target_id, instr(a.target_id, '|') + 1, 20))
                END,
                CASE a.target_kind WHEN 'key' THEN
                    (SELECT u.public_id FROM api_keys k JOIN users u ON u.id = k.user_id WHERE k.public_id = a.target_id)
                END
         FROM audit_log a {} ORDER BY {order} LIMIT ?",
        conditions.text()
    );
    let json = |text: Option<String>| text.and_then(|text| serde_json::from_str(&text).ok());
    let mut statement = c.prepare_cached(&sql)?;
    let rows = statement
        .query_map(params_from_iter(conditions.values()), |r| {
            Ok(AuditRow {
                id: r.get(0)?,
                at: r.get(1)?,
                actor_kind: r.get(2)?,
                actor_name: r.get(3)?,
                tailnet_ip: r.get(4)?,
                tailnet_login: r.get(5)?,
                action: r.get(6)?,
                target_kind: r.get(7)?,
                target_id: r.get(8)?,
                target_name: r.get(13)?,
                target_customer: r.get(14)?,
                before: json(r.get(9)?),
                after: json(r.get(10)?),
                amount_idr_micro: r.get(11)?,
                note: r.get(12)?,
            })
        })?
        .collect::<Result<_, _>>()?;
    Ok(Part::cut(rows, limit, |row: &AuditRow| Cursor::new(row.at, row.id.to_string())))
}
