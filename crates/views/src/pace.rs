//! How fast money goes, and how long it lasts at that pace.

use std::collections::HashMap;

use blance_common::{KeyId, ModelId, Ms, UserId, Zone};
use blance_money::{MAX_AMOUNT, Micros};
use blance_store::{Conn, StoreError};
use serde::Serialize;

use crate::days::{DAY, Days, Span};
use crate::sql::count;

/// The pace is that of the last seven days, today included (PAR-036).
pub(crate) const WEEK: i32 = 7;
/// Further ahead nobody can tell: "More than 30 days".
const MOST_DAYS: i64 = 30;

/// Spending by key and by model on each day of a span.
#[derive(Clone, Debug)]
pub(crate) struct Spending {
    pub by_key: HashMap<KeyId, Vec<Micros>>,
    /// Requests of all of them on each day.
    pub requests: Vec<u64>,
    /// By model: how many requests, and what they cost.
    pub by_model: HashMap<ModelId, Vec<(u64, Micros)>>,
}

impl Spending {
    /// Reads it from the hourly totals, for all keys or for one. Each day is a question of its own: the database adds up
    /// the hours of a thousand keys much faster than it hands them over, and a day is little to sort.
    pub fn read(c: &Conn, user: UserId, key: Option<KeyId>, days: &Days, span: Span) -> Result<Self, StoreError> {
        let length = days.starts().len();
        let mut spending = Self { by_key: HashMap::new(), requests: vec![0; length], by_model: HashMap::new() };
        let (index, only) = if key.is_some() { ("INDEXED BY usage_hours_key", "AND key_id = ?4") } else { ("", "") };
        let mut statement = c.prepare_cached(&format!(
            "SELECT key_id, model_id, sum(cost), sum(requests) FROM usage_hours {index}
             WHERE user_id = ?1 AND hour >= ?2 AND hour < ?3 {only} GROUP BY key_id, model_id"
        ))?;
        for (n, (start, requests)) in days.starts().iter().zip(&mut spending.requests).enumerate() {
            let from = span.from.max(*start);
            let to = days.starts().get(n + 1).copied().unwrap_or(span.to);
            let mut rows = match key {
                Some(key) => statement.query((user, from, to, key))?,
                None => statement.query((user, from, to))?,
            };
            while let Some(row) = rows.next()? {
                let (cost, times): (Micros, u64) = (row.get(2)?, count(row, 3)?);
                *requests += times;
                let own = spending.by_key.entry(row.get(0)?).or_insert_with(|| vec![Micros::ZERO; length]);
                if let Some(sum) = own.get_mut(n) {
                    *sum = sum.saturating_add(cost);
                }
                let of_model = spending.by_model.entry(row.get(1)?).or_insert_with(|| vec![(0, Micros::ZERO); length]);
                if let Some(sum) = of_model.get_mut(n) {
                    *sum = (sum.0 + times, sum.1.saturating_add(cost));
                }
            }
        }
        Ok(spending)
    }

    /// The last seven days, today included.
    pub fn week(c: &Conn, user: UserId, key: Option<KeyId>, zone: &Zone) -> Result<Self, StoreError> {
        let span = week(zone, c.now());
        Self::read(c, user, key, &Days::new(zone, span), span)
    }

    pub fn of(&self, key: KeyId) -> &[Micros] {
        self.by_key.get(&key).map_or(&[], Vec::as_slice)
    }

    /// The last seven days of a key, when the span ends with today and is at least as long.
    pub fn week_of(&self, key: KeyId) -> &[Micros] {
        let days = self.of(key);
        &days[days.len().saturating_sub(WEEK as usize)..]
    }
}

pub(crate) fn week(zone: &Zone, now: Ms) -> Span {
    Span { from: zone.day_start_plus(now, 1 - WEEK), to: zone.day_start_plus(now, 1) }
}

pub(crate) fn total(amounts: &[Micros]) -> Micros {
    amounts.iter().copied().fold(Micros::ZERO, Micros::saturating_add)
}

/// Spending a day: that of a week by seven, also when some of its days had none.
pub(crate) fn per_day(week: Micros) -> Micros {
    Micros::new(week.get() / i64::from(WEEK))
}

/// Whole days that an amount lasts. `None`: nothing is spent, or it is more than thirty.
pub(crate) fn days_left(amount: Micros, pace: Micros) -> Option<i32> {
    if !pace.is_positive() || amount.is_negative() {
        return None;
    }
    i32::try_from(amount.get() / pace.get()).ok().filter(|days| i64::from(*days) <= MOST_DAYS)
}

/// The day on which an amount runs out: its first moment.
pub(crate) fn runs_out(zone: &Zone, now: Ms, amount: Micros, pace: Micros) -> Option<Ms> {
    days_left(amount, pace).map(|days| zone.day_start_plus(now, days))
}

/// The pace of a key while it worked: a key that stopped yesterday has spent nothing today, and an amount that lasts for
/// a week of silence would stop it again tomorrow.
pub(crate) fn while_working(days: &[Micros]) -> Micros {
    let first = days.iter().position(|d| d.is_positive());
    let last = days.iter().rposition(|d| d.is_positive());
    match first.zip(last) {
        Some((first, last)) => {
            let length = i64::try_from(last - first + 1).unwrap_or(1);
            Micros::new(total(&days[first..=last]).get() / length)
        }
        None => Micros::ZERO,
    }
}

/// Before the first spending is two days old nobody can tell how long money lasts (50-web.md 0.13).
pub(crate) const fn two_days_ago(now: Ms) -> Ms {
    Ms::new(now.get() - 2 * DAY)
}

/// One amount by which a cap can be raised, and how long it lasts then (PAR-057).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Raise {
    /// The new cap, whole rupiah.
    pub cap_idr: i64,
    /// What is added.
    pub add_idr: i64,
    /// Whole days that the added amount lasts at the pace of this key. `None`: it is too early to say, or the cap starts
    /// again every day, week or month and the amount with it.
    pub days: Option<i64>,
    /// The one to offer first.
    pub chosen: bool,
}

const AMOUNTS: [i64; 11] =
    [10_000, 25_000, 50_000, 100_000, 250_000, 500_000, 1_000_000, 2_500_000, 5_000_000, 10_000_000, 25_000_000];

/// Up to four amounts to raise a cap by, from the first one that lasts at least a day. `spent` and `held` count when the
/// cap was set below them: the new one always leaves room. `lasts` says whether the days mean anything.
pub(crate) fn raises(cap: Micros, spent: Micros, held: Micros, pace: Micros, lasts: bool) -> Vec<Raise> {
    let days = |add: i64| pace.is_positive().then(|| Micros::rupiah(add).get() / pace.get());
    let fits = |add: &i64| days(*add).is_none_or(|days| days >= 1);
    let first = AMOUNTS.iter().position(fits).unwrap_or(AMOUNTS.len() - 1);
    // Without a pace the amounts of the form for a new key are the usual ones.
    let first = if pace.is_positive() { first } else { 1 };
    // A cap is shown in whole rupiah; what is spent may have a fraction.
    let from = cap.max(spent.saturating_add(held));
    let whole = from.get().div_euclid(1_000_000) + i64::from(from.get().rem_euclid(1_000_000) > 0);
    AMOUNTS
        .iter()
        .skip(first.min(AMOUNTS.len() - 4))
        .take(4)
        .enumerate()
        .map(|(n, add)| Raise {
            cap_idr: whole + add,
            add_idr: *add,
            days: days(*add).filter(|_| lasts),
            chosen: n == 1,
        })
        .filter(|raise| raise.cap_idr <= MAX_AMOUNT.whole_rupiah())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const RP: fn(i64) -> Micros = Micros::rupiah;

    #[test]
    fn par_036_whole_days_and_nothing_beyond_thirty() {
        let pace = Micros::new(188_204_000_000 / 7);
        assert_eq!(days_left(RP(202_268), pace), Some(7));
        assert_eq!(days_left(RP(1), pace), Some(0));
        assert_eq!(days_left(RP(0), pace), Some(0));
        assert_eq!((days_left(RP(300), RP(10)), days_left(RP(310), RP(10))), (Some(30), None));
        assert_eq!((days_left(RP(5), RP(0)), days_left(RP(-5), RP(1))), (None, None));
    }

    #[test]
    fn a_stopped_key_keeps_the_pace_it_had() {
        let days = [0, 0, 0, 0, 26_049, 22_851, 0].map(RP);
        assert_eq!(while_working(&days), RP(24_450));
        assert_eq!(while_working(&[RP(0); 7]), RP(0));
        assert_eq!(while_working(&[]), RP(0));
    }

    #[test]
    fn par_057_the_amounts_of_the_designs() {
        let offers = |raises: Vec<Raise>| raises.iter().map(|r| (r.add_idr, r.cap_idr, r.days)).collect::<Vec<_>>();
        let stopped = raises(RP(48_900), RP(48_900), RP(0), RP(24_450), true);
        assert!(stopped[1].chosen && stopped.iter().filter(|r| r.chosen).count() == 1);
        assert_eq!(
            offers(stopped),
            [
                (25_000, 73_900, Some(1)),
                (50_000, 98_900, Some(2)),
                (100_000, 148_900, Some(4)),
                (250_000, 298_900, Some(10))
            ]
        );
        let near = raises(RP(32_600), RP(28_451), RP(400), Micros::new(15_243_000_000 / 7), true);
        assert_eq!(
            offers(near)[..3],
            [(10_000, 42_600, Some(4)), (25_000, 57_600, Some(11)), (50_000, 82_600, Some(22))]
        );
    }

    #[test]
    fn an_amount_says_no_days_when_they_would_mean_nothing() {
        let daily = raises(RP(10_000), RP(10_000), RP(0), RP(10_000), false);
        assert_eq!(
            daily.iter().map(|r| (r.add_idr, r.days)).collect::<Vec<_>>()[..2],
            [(10_000, None), (25_000, None)]
        );
    }

    #[test]
    fn a_new_cap_is_always_above_what_is_spent_and_never_too_large() {
        let low = raises(RP(10_000), Micros::new(50_000_500_000), RP(200), RP(0), true);
        assert_eq!((low[0].cap_idr, low[0].days), (50_201 + 25_000, None));
        let most = raises(RP(999_980_000), RP(999_980_000), RP(0), RP(0), true);
        assert!(most.is_empty());
        let fast = raises(RP(1), RP(1), RP(0), RP(900_000_000), true);
        assert_eq!(fast.last().map(|r| r.add_idr), Some(25_000_000));
    }
}
