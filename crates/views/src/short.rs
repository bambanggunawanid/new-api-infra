//! Whether the credit of an account still covers what it sends. Prepaid credit rarely ends at zero: the most a request can
//! cost is held before it starts, so requests are refused while a few rupiah are left.

use blance_common::{Ms, UserId, Zone};
use blance_money::Micros;
use blance_shapes::{Balance, Code};
use blance_store::{Conn, StoreError};
use rusqlite::OptionalExtension as _;

use crate::days::{DAY, hour_of};
use crate::pace::{self, Spending};

/// Credit is missing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Short {
    /// What the newest request could have cost. `None`: the balance is empty, nothing can be asked at all.
    pub needed: Option<Micros>,
    /// What is left does not last a day, so nothing is likely to be answered. Otherwise only the newest request was too
    /// large, and smaller ones may pass.
    pub refuses_all: bool,
}

/// `None`: the balance covers what this account usually sends, as far as anybody can tell. A refusal counts until a later
/// request was answered, or until there is more credit than it needed.
pub(crate) fn short(c: &Conn, user: UserId, zone: &Zone, balance: &Balance) -> Result<Option<Short>, StoreError> {
    if balance.balance_idr_micro < Micros::rupiah(1) {
        return Ok(Some(Short { needed: None, refuses_all: true }));
    }
    if balance.running_requests > 0 {
        return Ok(None);
    }
    let sql = "SELECT last_at, last_needed FROM refusals WHERE user_id = ?1 AND hour >= ?2 AND code = ?3
               ORDER BY hour DESC, last_at DESC LIMIT 1";
    let from = hour_of(Ms::new(c.now().get().saturating_sub(31 * DAY)));
    let newest: Option<(Ms, Option<Micros>)> = c
        .prepare_cached(sql)?
        .query_row((user, from, Code::BalanceExhausted.as_str()), |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()?;
    let Some((at, Some(needed))) = newest else { return Ok(None) };
    if needed <= balance.free_idr_micro || crate::home::last_answer(c, user)?.is_some_and(|answer| answer >= at) {
        return Ok(None);
    }
    let spending = Spending::week(c, user, None, zone)?;
    let week = spending.by_key.values().map(|days| pace::total(days)).fold(Micros::ZERO, Micros::saturating_add);
    let pace = pace::per_day(week);
    Ok(Some(Short { needed: Some(needed), refuses_all: !pace.is_positive() || balance.balance_idr_micro < pace }))
}
