//! How much credit the staff may give without a payment behind it.

use blance_common::{OperatorId, wib};
use blance_money::Micros;
use blance_store::{Conn, StoreError};
use rusqlite::OptionalExtension as _;

use crate::Role;

/// The most credit without a confirmed payment that one of the staff may give in one day in Jakarta (35-security.md 8).
pub const STAFF_DAILY: Micros = Micros::rupiah(1_000_000);

/// How much credit without a confirmed payment this operator may still give today: `None` for an owner, who has no limit.
///
/// Everything that gives such credit asks this in the transaction that gives it: credit added by hand, and the part of a
/// payment order that is more than what the provider says arrived (`orders.received`, field `rupiah`).
pub fn staff_room(c: &Conn, operator: OperatorId) -> Result<Option<Micros>, StoreError> {
    let sql = "SELECT name, role FROM operators WHERE id = ?1 AND state = 'active'";
    let found: Option<(String, String)> =
        c.prepare_cached(sql)?.query_row([operator], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
    // Somebody who was switched off a moment ago gives nothing any more.
    let Some((name, role)) = found else { return Ok(Some(Micros::ZERO)) };
    if Role::parse(&role) == Some(Role::Owner) {
        return Ok(None);
    }
    let given: Micros = c
        .prepare_cached(
            "SELECT coalesce(sum(CASE l.kind WHEN 'add' THEN l.amount
                                 ELSE max(0, l.amount - coalesce(json_extract(o.received, '$.rupiah'), 0) * 1000000) END), 0)
             FROM ledger l LEFT JOIN orders o ON l.kind = 'topup' AND o.id = l.ref
             WHERE l.actor = ?1 AND l.at >= ?2 AND l.kind IN ('add', 'topup')",
        )?
        .query_row((format!("operator:{name}"), wib::day_start(c.now())), |r| r.get(0))?;
    Ok(Some(STAFF_DAILY.minus_or_zero(given)))
}
