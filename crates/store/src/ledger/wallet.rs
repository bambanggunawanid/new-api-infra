use std::time::Duration;

use blance_common::UserId;
use blance_money::Micros;
use rusqlite::OptionalExtension as _;

use crate::{Conn, StoreError, Tx};

/// The balance of a customer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Wallet {
    pub balance: Micros,
    /// Held by running requests.
    pub held: Micros,
    /// Balance less held: what can be taken, and what a new request can use.
    pub free: Micros,
    /// The real input of a request was once larger than its bound: the provider counts every request first.
    pub strict_bound: bool,
    /// The customer is told when the balance falls below this.
    pub low_below: Micros,
    /// There is credit other than the welcome gift: something was paid and not all of it was taken back.
    pub paid: bool,
}

/// Makes the wallet of a new customer. Call it in the transaction that creates the customer.
pub fn open_wallet(tx: &Tx, user: UserId) -> Result<(), StoreError> {
    tx.prepare_cached("INSERT INTO wallets (user_id) VALUES (?1) ON CONFLICT (user_id) DO NOTHING")?.execute([user])?;
    Ok(())
}

pub fn wallet(c: &Conn, user: UserId) -> Result<Wallet, StoreError> {
    c.prepare_cached("SELECT balance, held, strict_bound, low_below, paid FROM wallets WHERE user_id = ?1")?
        .query_row([user], |r| {
            let (balance, held): (Micros, Micros) = (r.get(0)?, r.get(1)?);
            Ok(Wallet {
                balance,
                held,
                free: balance - held,
                strict_bound: r.get(2)?,
                low_below: r.get(3)?,
                paid: r.get(4)?,
            })
        })
        .optional()?
        .ok_or(StoreError::NotFound("the wallet"))
}

/// Sets the level below which the customer is told that credit is running low. 0 switches it off.
pub fn set_low_level(tx: &Tx, user: UserId, level: Micros) -> Result<(), StoreError> {
    let changed = tx
        .prepare_cached(
            "UPDATE wallets SET low_below = ?2, low_told_at = CASE WHEN balance >= ?2 THEN NULL ELSE low_told_at END
             WHERE user_id = ?1",
        )?
        .execute((user, level))?;
    if changed == 1 { Ok(()) } else { Err(StoreError::NotFound("the wallet")) }
}

/// Lets an operator end the strict bound (3.3). Only a loss switches it on, so `true` leaves it as it is.
pub fn set_strict(tx: &Tx, user: UserId, strict: bool) -> Result<(), StoreError> {
    tx.prepare_cached("UPDATE wallets SET strict_bound = min(strict_bound, ?2) WHERE user_id = ?1")?
        .execute((user, strict))?;
    Ok(())
}

/// Ends the strict bound of everybody whose requests have cost us nothing for 30 days (3.3).
pub(crate) fn relax_strict(tx: &Tx) -> Result<u64, StoreError> {
    let since = tx.now().minus(Duration::from_secs(30 * 24 * 60 * 60));
    let changed = tx
        .prepare_cached(
            "UPDATE wallets SET strict_bound = 0 WHERE strict_bound = 1 AND NOT EXISTS
             (SELECT 1 FROM usage_hours u WHERE u.user_id = wallets.user_id AND u.hour >= ?1 AND u.absorbed > 0)",
        )?
        .execute([since])?;
    Ok(u64::try_from(changed).unwrap_or(u64::MAX))
}
