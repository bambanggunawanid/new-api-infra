//! What operators ask. Every function takes the operator, so that nobody else can call it. Days and months are those of
//! Jakarta. Nothing here shows the secret of a key or of a provider.

mod codes;
mod customer;
mod customers;
mod health;
mod journal;
mod log;
mod margin;
mod orders;
mod serving;
mod tasks;
mod today;

use blance_accounts::Operator;
use blance_common::{Ms, UserId, Zone, wib};
use blance_store::{Conn, StoreError};
use rusqlite::OptionalExtension as _;

pub use codes::{CodeRow, CodeStatus, CodeSums, Codes, codes};
pub use customer::{CustomerPage, SecurityEvent, customer};
pub use customers::{CustomerFilter, CustomerOrder, CustomerRow, CustomerView, Customers, customers};
pub use health::{Health, Outbox, Server, Speed, SwitchRow, health, switches};
pub use journal::{AuditFilter, AuditRow, LedgerRow, audit, ledger, ledger_of};
pub use log::{LogFilter, LogPage, LogRow, OpsRequest, log, request};
pub use margin::{Margin, MarginRow, Month, ProviderMonth, margin, provider_month};
pub use orders::{
    Money, OrderFacts, OrderFilter, OrderPage, OrderRow, StoredMessage, Trail, UnknownPayment, money, order, orders,
    unknown,
};
pub use serving::{Obstacle, Serving, Silence, Silent, obstacle, serving, silence};
pub use tasks::{Task, waiting};
pub use today::{CameIn, ProviderToday, Today, Work, today};

use crate::days::{DAY, Span};

/// So many days in Jakarta, today included.
fn last_days(now: Ms, days: i64) -> Span {
    let end = wib::next_day(now);
    Span { from: Ms::new(end.get() - days.max(1) * DAY), to: end }
}

fn jakarta() -> Zone {
    Zone::jakarta()
}

/// The state that a provider or a model had before this operator stopped it. `None`: the last line of the log about it is
/// something else, or from somebody else, so an owner has to start it again.
pub fn own_stop(c: &Conn, op: &Operator, stopped: &str, target: (&str, &str)) -> Result<Option<String>, StoreError> {
    let sql = "SELECT iif(action = ?3 AND actor_name = ?4 AND after_json ->> '$.state' = 'off', before_json ->> '$.state', NULL)
               FROM audit_log WHERE target_kind = ?1 AND target_id = ?2 ORDER BY id DESC LIMIT 1";
    let row = (target.0, target.1, stopped, &op.name);
    Ok(c.prepare_cached(sql)?.query_row(row, |r| r.get::<_, Option<String>>(0)).optional()?.flatten())
}

/// The customer somebody means with a whole id, a whole user name or a complete address. Money goes to nobody by half a
/// name.
pub fn find(c: &Conn, _: &Operator, text: &str) -> Result<Option<crate::Who>, StoreError> {
    let Some(user) = find_customer(c, text)? else { return Ok(None) };
    let who = |r: &rusqlite::Row<'_>| Ok(crate::Who { id: r.get(0)?, name: r.get(1)? });
    Ok(Some(c.prepare_cached("SELECT public_id, username FROM users WHERE id = ?1")?.query_row([user], who)?))
}

/// Who has set the stop that a thing has now, by the log: `action` is `key.blocked` or `customer.frozen`.
pub fn stopped_by(c: &Conn, _: &Operator, action: &str, target: (&str, &str)) -> Result<Option<String>, StoreError> {
    let sql = "SELECT actor_name FROM audit_log WHERE target_kind = ?1 AND target_id = ?2 AND action = ?3
               ORDER BY id DESC LIMIT 1";
    Ok(c.prepare_cached(sql)?.query_row((target.0, target.1, action), |r| r.get(0)).optional()?)
}

/// The customer somebody means: an id, a user name, or a complete address.
fn find_customer(c: &Conn, text: &str) -> Result<Option<UserId>, StoreError> {
    let text = text.trim();
    let mut by_name = c.prepare_cached("SELECT id FROM users WHERE public_id = ?1 OR username = ?2")?;
    if let Some(user) = by_name.query_row((text, text.to_lowercase()), |r| r.get(0)).optional()? {
        return Ok(Some(user));
    }
    if !text.contains('@') {
        return Ok(None);
    }
    // Addresses are sealed. Only the hash of the whole one can be compared, with every lookup key there still is.
    let mut by_address = c.prepare_cached("SELECT id FROM users WHERE email_key = ?1")?;
    for hash in c.vault().macs(blance_vault::Domain::Email, text.to_lowercase().as_bytes()) {
        if let Some(user) = by_address.query_row([hash], |r| r.get(0)).optional()? {
            return Ok(Some(user));
        }
    }
    Ok(None)
}
