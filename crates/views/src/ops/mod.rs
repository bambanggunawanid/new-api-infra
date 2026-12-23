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
mod tasks;
mod today;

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
pub use tasks::Task;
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
