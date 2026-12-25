//! What all keys of one token may spend together (35-security.md 5).

use blance_common::{KeyId, Ms, UserId, wib};
use blance_money::Micros;
use blance_shapes::CapPeriod;
use blance_store::{Conn, StoreError, ledger};

use crate::house::programs::{Grant, Holder};

/// Whether everything the token has made still fits in its allowance, whatever its keys spend from now on.
///
/// Two sums must fit. In the running window of the allowance: what each key has spent, what is left of its cap, and its
/// whole cap for every window of the cap that still begins. In a later window: every cap as often as it can come. So a
/// token that has spent a cap cannot lower it, delete the key or change its period and spend again.
pub(crate) fn check(c: &Conn, grant: &Grant) -> Result<bool, StoreError> {
    let (column, row) = match &grant.holder {
        Holder::Device { row, .. } => ("device_id", *row),
        Holder::Token { row, .. } => ("token_id", *row),
    };
    let sql = format!("SELECT id FROM api_keys WHERE user_id = ?1 AND {column} = ?2");
    let mut statement = c.prepare_cached(&sql)?;
    let keys = statement.query_map((grant.customer.user, row), |r| r.get(0))?.collect::<Result<Vec<KeyId>, _>>()?;
    let (period, now) = (grant.allowance_period, c.now());
    let (mut this, mut later) = (Micros::ZERO, Micros::ZERO);
    for key in keys {
        let money = ledger::key_money(c, key, now)?;
        this = this.saturating_add(spent(c, grant.customer.user, key, period, now)?);
        // Requests that still run on a deleted key can cost more than they hold, up to its cap.
        if money.deleted && !money.held.is_positive() {
            continue;
        }
        let left = money.left.saturating_add(money.held);
        this = this.saturating_add(left);
        if money.deleted || money.period == CapPeriod::Total {
            later = later.saturating_add(left);
            continue;
        }
        let (Some(end), Some(most)) = (next(period, now), windows(period, money.period)) else { return Ok(false) };
        this = this.saturating_add(times(money.cap, begins(money.period, now, end)));
        later = later.saturating_add(times(money.cap, most));
    }
    Ok(this <= grant.allowance && later <= grant.allowance)
}

fn times(cap: Micros, count: i64) -> Micros {
    Micros::new(cap.get().saturating_mul(count))
}

/// When the next window of a period begins. `None`: never.
fn next(period: CapPeriod, now: Ms) -> Option<Ms> {
    match period {
        CapPeriod::Total => None,
        CapPeriod::Day => Some(wib::next_day(now)),
        CapPeriod::Week => Some(wib::next_week(now)),
        CapPeriod::Month => Some(wib::next_month(now)),
    }
}

/// How many windows of a cap begin after `now` and before `end`, which is a month away at most.
fn begins(cap: CapPeriod, now: Ms, end: Ms) -> i64 {
    let mut count = 0;
    let mut at = next(cap, now);
    while let Some(begin) = at.filter(|begin| *begin < end) {
        count += 1;
        at = next(cap, begin);
    }
    count
}

/// How many windows of a cap one window of the allowance can touch, at most. `None`: no end of them.
const fn windows(allowance: CapPeriod, cap: CapPeriod) -> Option<i64> {
    match (allowance, cap) {
        (_, CapPeriod::Total) => Some(1),
        (CapPeriod::Total, _) => None,
        (CapPeriod::Month, CapPeriod::Day) => Some(31),
        // A month of 31 days can touch six weeks, and a week two months.
        (CapPeriod::Month, CapPeriod::Week) => Some(6),
        (CapPeriod::Week, CapPeriod::Day) => Some(7),
        (CapPeriod::Week, CapPeriod::Month) => Some(2),
        (CapPeriod::Day, _) | (CapPeriod::Week, CapPeriod::Week) | (CapPeriod::Month, CapPeriod::Month) => Some(1),
    }
}

/// What a key has spent in the current window of the allowance. Hourly totals are exact here: windows begin at a full hour.
fn spent(c: &Conn, user: UserId, key: KeyId, period: CapPeriod, now: Ms) -> Result<Micros, StoreError> {
    let since = match period {
        CapPeriod::Total => Ms::new(0),
        CapPeriod::Day => wib::day_start(now),
        CapPeriod::Week => wib::week_start(now),
        CapPeriod::Month => wib::month_start(now),
    };
    let sql = "SELECT coalesce(sum(cost), 0) FROM usage_hours WHERE user_id = ?1 AND hour >= ?2 AND key_id = ?3";
    Ok(c.prepare_cached(sql)?.query_row((user, since, key), |r| r.get(0))?)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Over ten years, hour by hour, no window of an allowance touches more windows of a cap than [`windows`] says.
    #[test]
    fn security_5_a_cap_counts_as_often_as_it_can_come() {
        let mut most = std::collections::BTreeMap::new();
        let mut now = Ms::parse("2026-12-23T03:00:00Z").unwrap();
        for _ in 0..3_653 * 4 {
            for (at, allowance) in CapPeriod::ALL.into_iter().enumerate() {
                for (of, cap) in CapPeriod::ALL.into_iter().enumerate() {
                    let Some(end) = next(allowance, now) else { continue };
                    // The running window and those that still begin.
                    let touched = 1 + begins(cap, now, end);
                    let entry = most.entry((at, of)).or_insert(0);
                    *entry = touched.max(*entry);
                    assert!(touched <= windows(allowance, cap).unwrap(), "{allowance:?} {cap:?}");
                }
            }
            now = now.plus(std::time::Duration::from_secs(6 * 3_600));
        }
        for ((at, of), touched) in most {
            let (allowance, cap) = (CapPeriod::ALL[at], CapPeriod::ALL[of]);
            assert_eq!(windows(allowance, cap), Some(touched), "{allowance:?} {cap:?}: it does happen");
        }
        assert_eq!(windows(CapPeriod::Total, CapPeriod::Day), None);
        assert_eq!(times(Micros::new(i64::MAX), 31), Micros::new(i64::MAX));
    }
}
