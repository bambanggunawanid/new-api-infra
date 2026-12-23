//! The facts behind the floor of tiles (50-web.md 0.13, 51-design.md 2).

use blance_accounts::Customer;
use blance_common::{Id, Key, KeyId, Ms, UserId, Zone};
use blance_money::Micros;
use blance_shapes::{Floor, FloorCredit, FloorDay, FloorKey, FloorSpend};
use blance_store::{Conn, StoreError, facts};
use rusqlite::OptionalExtension as _;

use crate::days::{Days, HOUR, Span, date, hour_of};
use crate::keys::{load_one, row_of};
use crate::names::Names;
use crate::pace::{self, Spending};

/// The longest floor, today included.
const MOST_DAYS: i32 = 31;

/// All credit of a customer: what came in, where it went, what is held and what is free.
///
/// It begins seven days ago or with the first credit, whichever is later, but not after the last credit, and never more
/// than 31 days ago. A withdrawal by an operator, or a payment taken back, is a credit below zero.
pub fn floor(c: &Conn, who: &Customer) -> Result<Floor, StoreError> {
    Ok(with_spending(c, who.user, &who.zone)?.0)
}

/// The floor, and what it was made from: spending by key and day, of the last seven days at least.
pub(crate) fn with_spending(c: &Conn, user: UserId, zone: &Zone) -> Result<(Floor, Spending), StoreError> {
    let now = c.now();
    let balance = facts::balance(c, user)?;
    let first: Option<Ms> = credit_at(c, user, "ASC")?;
    let last: Option<Ms> = credit_at(c, user, "DESC")?;

    let week = zone.day_start_plus(now, 1 - pace::WEEK);
    let today = zone.day_start(now);
    let start = first.map_or(week, |at| zone.day_start(at).max(week));
    let start = last.map_or(start, |at| zone.day_start(at).min(start));
    let start = start.clamp(zone.day_start_plus(now, 1 - MOST_DAYS), today);
    // Without any credit there is nothing to look back at.
    let start = if first.is_none() { today } else { start };

    let end = zone.day_start_plus(now, 1);
    // The pace needs the whole week, also when the floor begins later.
    let read = Span { from: start.min(week), to: end };
    let days = Days::new(zone, read);
    let spending = Spending::read(c, user, None, &days, read)?;
    let skipped = days.starts().partition_point(|at| *at < start);

    let credits: Vec<FloorCredit> = c
        .prepare_cached("SELECT at, amount FROM ledger WHERE user_id = ?1 AND at >= ?2 ORDER BY at, id")?
        .query_map((user, start), |r| Ok(FloorCredit { at: r.get(0)?, amount_idr_micro: r.get(1)? }))?
        .collect::<Result<_, _>>()?;
    let came_in: Micros = credits.iter().map(|c| c.amount_idr_micro).sum();
    let spent: Micros = spending.by_key.values().flat_map(|days| &days[skipped..]).copied().sum();
    // Only when the last credit is more than a month old: spending between it and the first day shown.
    let before = match last.map(|at| zone.day_start(at)) {
        Some(last) if last < start => spent_between(c, user, last, start)?,
        _ => Micros::ZERO,
    };
    let opening = balance.balance_idr_micro + spent - came_in + before;

    let week_total: Micros = spending.by_key.keys().flat_map(|key| spending.week_of(*key)).copied().sum();
    let pace = pace::per_day(week_total);
    let too_early = is_too_early(c, user, now)?;
    let names = Names::read(c, user, spending.by_key.keys().copied())?;
    let floor = Floor {
        start,
        now,
        time_zone: zone.name().to_owned(),
        opening_idr_micro: opening,
        credits,
        before_idr_micro: before,
        days: by_day(zone, &days, skipped, &spending, &names),
        held_idr_micro: balance.held_idr_micro,
        running_requests: balance.running_requests,
        free_idr_micro: balance.free_idr_micro,
        pace_idr_micro: pace,
        lasts_until: if too_early || !balance.balance_idr_micro.is_positive() {
            None
        } else {
            pace::runs_out(zone, now, balance.balance_idr_micro, pace)
        },
        too_early,
        keys: shown(names, &spending, skipped),
    };
    Ok((floor, spending))
}

/// The cap of one key as a floor: it opens with the cap of the running period, and what is left of it is free.
pub fn key_floor(c: &Conn, who: &Customer, key: Id<Key>) -> Result<Floor, StoreError> {
    let (now, zone) = (c.now(), &who.zone);
    let number = row_of(c, who, key)?;
    let row = load_one(c, who.user, zone, number)?;
    let key = &row.key;

    let start =
        zone.day_start(key.period_started_at).max(zone.day_start_plus(now, 1 - MOST_DAYS)).min(zone.day_start(now));
    let end = zone.day_start_plus(now, 1);
    let days = Days::new(zone, Span { from: start, to: end });
    // The first day can have hours before the period. They belong to the last one.
    let span = Span { from: start.max(hour_of(key.period_started_at)), to: end };
    let spending = Spending::read(c, who.user, Some(number), &days, span)?;
    let shown = pace::total(spending.of(number));
    // A cap may be set below what is spent and held: then nothing is free, and the picture still adds up.
    let opening = key.cap_idr_micro.max(key.spent_idr_micro + key.held_idr_micro);
    let names = Names::one(number, FloorKey { id: key.id, name: key.name.clone(), tile: key.tile });
    Ok(Floor {
        start,
        now,
        time_zone: zone.name().to_owned(),
        opening_idr_micro: opening,
        credits: Vec::new(),
        before_idr_micro: key.spent_idr_micro - shown,
        days: by_day(zone, &days, 0, &spending, &names),
        held_idr_micro: key.held_idr_micro,
        running_requests: row.running,
        free_idr_micro: opening - key.spent_idr_micro - key.held_idr_micro,
        pace_idr_micro: pace::per_day(pace::total(&row.week)),
        lasts_until: row.reaches_on,
        too_early: row.too_early,
        keys: names.all(),
    })
}

/// The time of the first or the last credit that came in.
fn credit_at(c: &Conn, user: UserId, order: &str) -> Result<Option<Ms>, StoreError> {
    let sql = format!("SELECT at FROM ledger WHERE user_id = ?1 AND amount > 0 ORDER BY at {order} LIMIT 1");
    Ok(c.prepare_cached(&sql)?.query_row([user], |r| r.get(0)).optional()?)
}

pub(crate) fn spent_between(c: &Conn, user: UserId, from: Ms, to: Ms) -> Result<Micros, StoreError> {
    let sql = "SELECT coalesce(sum(cost), 0) FROM usage_hours WHERE user_id = ?1 AND hour >= ?2 AND hour < ?3";
    Ok(c.prepare_cached(sql)?.query_row((user, from, to), |r| r.get(0))?)
}

/// The first spending is less than two days old, or there was none: no forecast yet.
fn is_too_early(c: &Conn, user: UserId, now: Ms) -> Result<bool, StoreError> {
    let sql = "SELECT hour FROM usage_hours WHERE user_id = ?1 AND cost > 0 ORDER BY hour LIMIT 1";
    let hour: Option<Ms> = c.prepare_cached(sql)?.query_row([user], |r| r.get(0)).optional()?;
    let Some(hour) = hour else { return Ok(true) };
    // The moment itself is in the request. An old one is gone, and then its hour is old enough.
    let sql = "SELECT min(started_at) FROM requests WHERE user_id = ?1 AND started_at >= ?2 AND started_at < ?3
               AND cost > 0";
    let first: Option<Ms> = c.prepare_cached(sql)?.query_row((user, hour, Ms::new(hour.get() + HOUR)), |r| r.get(0))?;
    Ok(first.unwrap_or(hour) > pace::two_days_ago(now))
}

fn by_day(zone: &Zone, days: &Days, skipped: usize, spending: &Spending, names: &Names) -> Vec<FloorDay> {
    let one = |(n, at): (usize, &Ms)| {
        let mut spent: Vec<FloorSpend> = spending
            .by_key
            .iter()
            .filter_map(|(key, days)| {
                let amount = days.get(n).copied().filter(|a| a.is_positive())?;
                Some(FloorSpend { key_id: names.of(*key)?.id, amount_idr_micro: amount })
            })
            .collect();
        spent.sort_by_key(|s| (std::cmp::Reverse(s.amount_idr_micro), s.key_id));
        FloorDay { date: date(zone, *at), starts_at: *at, spent }
    };
    days.starts().iter().enumerate().skip(skipped).map(one).collect()
}

/// The keys that spent something on the days shown, the largest first.
fn shown(mut names: Names, spending: &Spending, skipped: usize) -> Vec<FloorKey> {
    let mut sums: Vec<(Micros, KeyId)> =
        spending.by_key.iter().map(|(key, days)| (pace::total(&days[skipped..]), *key)).collect();
    sums.retain(|(sum, _)| sum.is_positive());
    sums.sort_by_key(|(sum, key)| (std::cmp::Reverse(*sum), *key));
    sums.iter().filter_map(|(_, key)| names.take(*key)).collect()
}
