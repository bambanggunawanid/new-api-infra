//! Clocks that jump. 10-money.md 3.4: for a key time never runs backwards, by at most one day.

use std::time::{Duration, Instant};

use blance_common::{KeyId, TestClock, UserId, random_bytes};
use blance_shapes::{CapPeriod, Notice};
use blance_store::ledger::{self, Admission};
use blance_store::names::Channel;
use blance_store::{Store, outbox};

use crate::common::*;

const MS: fn(u64) -> Duration = Duration::from_millis;

fn random(below: u64) -> u64 {
    u64::from_le_bytes(random_bytes()) % below
}

fn number(below: u64) -> i64 {
    i64::try_from(random(below)).unwrap()
}

/// One of several.
fn pick<T: Copy>(of: &[T]) -> T {
    of[usize::try_from(random(of.len() as u64)).unwrap()]
}

/// Two servers with clocks that jump, over midnights and ends of months: every sum stays right.
async fn jump(time: Duration) {
    let start = Instant::now();
    let mut steps = 0;
    while start.elapsed() < time {
        let db = Db::shop().await;
        db.write(|tx| {
            add_credit(tx, UserId(1), RP(50_000_000))?;
            add_credit(tx, UserId(2), RP(1_000_000))?;
            for (user, period) in
                [(1, CapPeriod::Day), (1, CapPeriod::Week), (1, CapPeriod::Month), (2, CapPeriod::Day)]
            {
                key(tx, UserId(user), RP(3_000), period)?;
            }
            Ok(())
        })
        .await;
        let skewed = TestClock::default();
        let other = Store::open(&db.path, options(&skewed)).unwrap();
        let mut now = at("2026-12-31T16:59:58Z");
        let mut running = Vec::new();
        for _ in 0..400 {
            steps += 1;
            if random(4) == 0 {
                let edge = [
                    at("2026-12-31T17:00:00Z"),
                    at("2027-01-03T17:00:00Z"),
                    at("2027-01-31T17:00:00Z"),
                    at("2027-02-28T17:00:00Z"),
                ];
                now = match random(6) {
                    0 => pick(&edge).plus(MS(random(3))),
                    1 => pick(&edge).minus(MS(1 + random(3))),
                    2 => now.plus(MS(random(3_600_000 * 30))),
                    3 => now.minus(MS(random(3_600_000 * 30))),
                    4 => now.minus(MS(random(3_000))),
                    _ => now.plus(MS(random(3_000))),
                };
                db.clock.set(now);
                skewed.set(if random(2) == 0 { now.plus(MS(random(5_000))) } else { now.minus(MS(random(5_000))) });
            }
            let store = if random(2) == 0 { db.store.clone() } else { other.clone() };
            match random(10) {
                0..5 => {
                    let mut ask = want(output(10 + random(900)));
                    ask.key = KeyId(1 + number(5));
                    match store.write(move |tx| ledger::reserve(tx, &ask)).await.unwrap() {
                        Admission::Reserved(r) => running.push(r.request),
                        Admission::Refused(_) => {}
                    }
                }
                5..9 if !running.is_empty() => {
                    let request = running.swap_remove(usize::try_from(random(running.len() as u64)).unwrap());
                    let settle = used(request, random(1_100));
                    store.write(move |tx| ledger::settle(tx, &settle)).await.unwrap();
                }
                _ => {
                    let period = pick(&[CapPeriod::Total, CapPeriod::Day, CapPeriod::Week, CapPeriod::Month]);
                    let (key, cap) = (KeyId(1 + number(5)), RP(500 + number(6_000)));
                    store.write(move |tx| ledger::set_cap(tx, key, cap, period, tx.now())).await.unwrap();
                }
            }
            let mut violations = db.read(ledger::check).await;
            violations.retain(|v| v.rule != "INV-8");
            assert!(violations.is_empty(), "after {steps} steps at {now:?}: {violations:#?}");
        }
    }
    println!("{steps} steps");
}

#[tokio::test(flavor = "multi_thread")]
async fn money_3_4_two_clocks_that_jump_break_no_sum() {
    jump(MS(2_000)).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "takes a minute"]
async fn money_3_4_two_clocks_that_jump_for_long_break_no_sum() {
    jump(MS(40_000)).await;
}

/// The clock was wrong for one request. The daily cap of the key begins anew on the following days, the sums stay right
/// also on the day that the clock had shown, and the operators hear of it.
#[tokio::test]
async fn money_3_4_a_clock_that_was_far_ahead_once_does_not_stop_the_days_of_a_key() {
    for ahead in [2, 40, 365] {
        let db = Db::shop().await;
        db.write(|tx| ledger::set_cap(tx, KeyId(1), RP(1_000), CapPeriod::Day, tx.now())).await;
        let right = db.store.now();
        db.request(100).await;
        db.clock.set(right.plus(ahead * DAY));
        db.request(10).await;
        db.clock.set(right);
        assert_eq!((db.key().await.spent, db.key().await.left), (RP(100), RP(900)), "today goes on where it was");
        db.request(900).await;
        db.is_sound().await;
        assert!(matches!(db.reserve(whole(10)).await, Admission::Refused(_)), "today is used up");
        for day in 1..=30.min(ahead + 1) {
            db.clock.set(right.plus(day * DAY));
            let spent = db.key().await.spent;
            assert_eq!(spent, if day == ahead { RP(10) } else { RP(0) }, "day {day}");
            db.request(500).await;
            assert_eq!(db.key().await.spent, RP(500) + spent);
            db.is_sound().await;
        }
        let alerts: i64 = db.one("SELECT count(*) FROM outbox WHERE dedupe_key LIKE 'clock:%'").await;
        assert_eq!(alerts, 1);
    }
}

/// Up to a day the clock is waited for: a step over midnight must not hand out the same day twice.
#[tokio::test]
async fn money_3_4_a_clock_that_was_a_little_ahead_is_waited_for() {
    let db = Db::shop().await;
    db.write(|tx| ledger::set_cap(tx, KeyId(1), RP(1_000), CapPeriod::Day, tx.now())).await;
    let right = db.store.now();
    db.clock.set(right.plus(DAY));
    db.request(600).await;
    db.clock.set(right);
    assert_eq!(db.key().await.spent, RP(600));
    let held = db.hold(whole(400)).await;
    assert_eq!(held.started_at, right.plus(DAY));
    assert!(matches!(db.reserve(whole(1)).await, Admission::Refused(_)));
    assert_eq!(db.one::<i64>("SELECT count(*) FROM outbox WHERE dedupe_key LIKE 'clock:%'").await, 0);
    db.spend(held.request, 400).await;
    db.is_sound().await;
}

/// A cap that was changed while the clock was ahead must hold for the requests after it, too.
#[tokio::test]
async fn money_3_4_a_period_that_began_a_little_too_early_counts_at_once() {
    let db = Db::shop().await;
    let right = at("2026-12-23T16:00:00Z"); // 23:00 in Jakarta
    db.clock.set(right.plus(MINUTE * 120));
    db.write(|tx| ledger::set_cap(tx, KeyId(1), RP(1_000), CapPeriod::Day, tx.now())).await;
    db.clock.set(right);
    db.request(1_000).await;
    assert_eq!(db.key().await.spent, RP(1_000));
    assert!(matches!(db.reserve(whole(1)).await, Admission::Refused(_)));
    db.is_sound().await;
}

/// A hold that was made while the clock was far ahead belongs to that day, not to today.
#[tokio::test]
async fn money_3_4_a_hold_from_a_wrong_time_is_not_counted_today() {
    let db = Db::shop().await;
    db.write(|tx| ledger::set_cap(tx, KeyId(1), RP(1_000), CapPeriod::Day, tx.now())).await;
    let right = db.store.now();
    db.clock.set(right.plus(40 * DAY));
    let held = db.hold(output(300)).await;
    db.clock.set(right);
    db.request(100).await;
    assert_eq!(db.spend(held.request, 300).await.cost, RP(300));
    let key = db.key().await;
    assert_eq!((key.spent, key.spent_ever, key.held), (RP(100), RP(400), RP(0)));
    db.is_sound().await;
}

/// The clock was two hours ahead for a moment. The code that a customer waits for must still go out.
#[tokio::test]
async fn a_message_from_a_time_that_was_ahead_goes_out_at_once() {
    let db = Db::shop().await;
    let right = db.store.now();
    db.clock.set(right.plus(120 * MINUTE));
    db.write(|tx| outbox::push(tx, outbox::To::Operators, &Notice::Oddity { what: "x".to_owned() }, "a")).await;
    db.clock.set(right);
    let take = async || db.write(|tx| outbox::take(tx, Channel::TelegramOps, 5)).await;
    let id = take().await[0].id;
    assert!(take().await.is_empty(), "one sender has it for a minute");
    // Its sender fails while the clock is ahead again, this time by a day.
    db.clock.set(right.plus(DAY));
    db.write(move |tx| outbox::retry(tx, id, "timed out")).await;
    db.clock.set(right);
    assert_eq!(take().await.len(), 1);
}
