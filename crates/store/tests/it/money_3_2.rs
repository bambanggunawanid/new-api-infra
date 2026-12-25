//! What a request can cost: the reservation.

use std::time::Duration;

use blance_common::{KeyId, UserId};
use blance_money::{Ask, CacheAsk, LongRates, Micros, Price, Rates};
use blance_shapes::{CapPeriod, Code, KeyState};
use blance_store::ledger::{self, Admission, Ending, Refusal, Settle, Short, worst_case};

use crate::common::*;

fn short(refusal: Refusal) -> Short {
    match refusal {
        Refusal::Short(short) => short,
        other => panic!("{other:?}"),
    }
}

/// The dear model of the shop with 10 000 tokens of input, as in the contract's table.
fn golden(asked: u64) -> Ask {
    Ask { input: Micros::of_tokens(10_000, 92_130), output_rate: 368_520, asked, floor: asked.min(4_096) }
}

const STEP: Price = Price::Tokens {
    base: Rates { input: 1_000, output: 5_000, write_5m: 1_250, write_1h: 2_000, read: 100 },
    long: Some(LongRates {
        over: 1_000,
        rates: Rates { input: 4_000, output: 20_000, write_5m: 5_000, write_1h: 8_000, read: 400 },
    }),
};

#[tokio::test]
async fn money_3_2_the_hold_is_the_worst_input_plus_the_limit_at_the_output_price() {
    let db = Db::shop().await;
    let ask = worst_case(&STEP, 800, CacheAsk::Minutes5, 6_000, None);
    assert_eq!(ask, Ask { input: Micros::new(800 * 1_250), output_rate: 5_000, asked: 6_000, floor: 4_096 });
    let held = db.hold(ask).await;
    assert_eq!((held.hold, held.limit), (Micros::new(800 * 1_250 + 6_000 * 5_000), 6_000));
    let row: (Micros, Micros, i64, i64) = db
        .read(|c| {
            let sql = "SELECT hold_first, hold_last, limit_asked, limit_sent FROM requests";
            Ok(c.query_row(sql, (), |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?)
        })
        .await;
    assert_eq!(row, (held.hold, held.hold, 6_000, 6_000), "the limit that is sent is the one that was reserved");
}

#[tokio::test]
async fn money_3_2_the_kind_of_cache_decides_the_dearest_input_price() {
    for (cache, rate) in [(CacheAsk::None, 1_000), (CacheAsk::Minutes5, 1_250), (CacheAsk::Hour1, 2_000)] {
        assert_eq!(worst_case(&STEP, 500, cache, 1, None).input, Micros::new(500 * rate));
    }
}

#[tokio::test]
async fn money_3_2_above_the_long_limit_every_part_is_held_at_the_long_price() {
    let at = worst_case(&STEP, 1_000, CacheAsk::None, 100, None);
    assert_eq!((at.input, at.output_rate), (Micros::new(1_000 * 1_000), 5_000));
    let above = worst_case(&STEP, 1_001, CacheAsk::None, 100, None);
    assert_eq!((above.input, above.output_rate), (Micros::new(1_001 * 4_000), 20_000));
}

#[tokio::test]
async fn money_3_2_a_price_per_request_holds_exactly_that_price() {
    let db = Db::shop().await;
    let ask = worst_case(&Price::Request { each: RP(652) }, 900_000, CacheAsk::Hour1, 32_000, None);
    let held = db.write(move |tx| ledger::reserve(tx, &want_model(FLAT, ask))).await;
    let Admission::Reserved(held) = held else { panic!("{held:?}") };
    assert_eq!((held.hold, held.limit), (RP(652), 32_000));
}

#[tokio::test]
async fn money_3_2_the_floor_is_4096_or_the_thinking_budget_and_4096() {
    let floor = |asked, budget| worst_case(&STEP, 10, CacheAsk::None, asked, budget).floor;
    assert_eq!(floor(32_000, None), 4_096);
    assert_eq!(floor(500, None), 500);
    assert_eq!(floor(32_000, Some(10_000)), 14_096);
    assert_eq!(floor(12_000, Some(10_000)), 12_000);
    assert_eq!(floor(12_000, Some(u64::MAX)), 12_000);
}

/// The table of the contract, asked of the database itself: (left, asked → limit).
#[tokio::test]
async fn money_3_2_golden_limits() {
    for (left, asked, limit) in [
        (100_000, 8_000, Some(8_000)),
        (4_000, 8_000, Some(8_000)),
        (3_000, 8_000, Some(5_640)),
        (2_000, 8_000, None),
        (48_091, 128_000, Some(42_665)),
        (60_000, 128_000, Some(53_437)),
        (150_000, 128_000, Some(128_000)),
    ] {
        // Once with the key as the smaller side, once with the balance.
        for by_key in [true, false] {
            let db = Db::empty();
            let (balance, cap) = if by_key { (RP(500_000), RP(left)) } else { (RP(left), RP(500_000)) };
            let got = db
                .write(move |tx| {
                    shop(tx)?;
                    let user = customer(tx, "golden")?;
                    add_credit(tx, user, balance)?;
                    let key = key(tx, user, cap, CapPeriod::Total)?;
                    let reserve = ledger::Reserve { key, ..want_model(DEAR, golden(asked)) };
                    ledger::reserve(tx, &reserve)
                })
                .await;
            match (got, limit) {
                (Admission::Reserved(held), Some(limit)) => {
                    assert_eq!(held.limit, limit, "Rp {left} left, {asked} asked");
                    assert_eq!(held.hold, golden(asked).input + Micros::of_tokens(limit, 368_520));
                    assert_eq!((held.left, held.key_was_smaller), (RP(left), by_key));
                    assert_eq!(held.is_lowered(), limit < asked);
                }
                (Admission::Refused(refusal), None) => {
                    let code = if by_key { Code::KeyCap } else { Code::BalanceExhausted };
                    assert_eq!(refusal.code(), code);
                }
                (got, limit) => panic!("Rp {left} left, {asked} asked: {got:?}, not {limit:?}"),
            }
            db.is_sound().await;
        }
    }
}

#[tokio::test]
async fn money_3_2_left_is_the_smaller_of_balance_and_cap_after_everything_that_is_held() {
    let db = Db::shop().await;
    // Balance 100.000, cap 50.000.
    assert_eq!(db.hold(output(8_000)).await.left, RP(50_000));
    assert_eq!(db.hold(output(8_000)).await.left, RP(42_000));
    db.write(|tx| ledger::set_cap(tx, KeyId(1), RP(500_000), CapPeriod::Total, tx.now())).await;
    let held = db.hold(output(8_000)).await;
    assert_eq!((held.left, held.key_was_smaller), (RP(84_000), false));
}

#[tokio::test]
async fn money_3_2_a_thinking_budget_is_paid_whole_or_the_request_is_refused() {
    let db = Db::shop().await;
    let thinking = |budget: u64| Ask { floor: budget + 4_096, ..output(64_000) };
    // Rp 50.000 pay for 50 000 tokens; a third of that would be below the budget.
    assert_eq!(db.hold(thinking(20_000)).await.limit, 24_096);
    let refusal = short(db.refusal(thinking(30_000)).await);
    assert_eq!((refusal.code, refusal.least, refusal.fits), (Code::CreditReserved, RP(34_096), 25_904));
}

#[tokio::test]
async fn money_3_2_refused_with_429_when_only_running_requests_are_in_the_way() {
    let db = Db::shop().await;
    db.hold(whole(46_000)).await;
    // 4.000 are left, and the floor is 4 096 tokens. Alone it would fit, so it is worth trying again.
    let refusal = short(db.refusal(output(8_000)).await);
    assert_eq!((refusal.code, refusal.left, refusal.fits), (Code::CreditReserved, RP(4_000), 4_000));
    assert_eq!((refusal.least, refusal.most), (RP(4_096), RP(8_000)));
    // One that would not fit alone either is told so.
    assert_eq!(short(db.refusal(Ask { input: RP(46_000), ..output(8_000) }).await).code, Code::KeyCap);
}

#[tokio::test]
async fn money_3_2_refused_with_402_for_the_cap_when_the_cap_is_the_smaller_side() {
    let db = Db::shop().await;
    let refusal = short(db.refusal(Ask { input: RP(60_000), ..output(8_000) }).await);
    assert_eq!(
        refusal,
        Short { code: Code::KeyCap, left: RP(50_000), least: RP(64_096), most: RP(68_000), fits: 0, cut_at: None }
    );
}

#[tokio::test]
async fn security_5_a_refusal_for_the_cap_names_what_the_key_has_and_never_what_the_account_has() {
    let db = Db::shop().await;
    // Of the credit of Rp 100.000 another key holds Rp 90.000. This one has spent nothing of its Rp 12.000.
    let other = db.write(|tx| key(tx, UserId(1), RP(95_000), CapPeriod::Total)).await;
    db.write(move |tx| ledger::reserve(tx, &ledger::Reserve { key: other, ..want(whole(90_000)) })).await;
    db.write(|tx| ledger::set_cap(tx, KeyId(1), RP(12_000), CapPeriod::Total, tx.now())).await;
    let refusal = short(db.refusal(Ask { input: RP(9_000), ..output(8_000) }).await);
    assert_eq!((refusal.code, refusal.left, refusal.fits), (Code::KeyCap, RP(12_000), 3_000));
    // One that the cap allows only waits for the others.
    let refusal = short(db.refusal(Ask { input: RP(7_000), ..output(8_000) }).await);
    assert_eq!((refusal.code, refusal.left, refusal.fits), (Code::CreditReserved, RP(10_000), 3_000));
}

#[tokio::test]
async fn money_3_2_refused_with_402_for_the_balance_when_the_balance_is_the_smaller_side_or_equal() {
    let db = Db::shop().await;
    db.write(|tx| ledger::set_cap(tx, KeyId(1), RP(100_000), CapPeriod::Total, tx.now())).await;
    let ask = Ask { input: RP(98_000), ..output(8_000) };
    let refusal = short(db.refusal(ask).await);
    assert_eq!((refusal.code, refusal.left, refusal.fits), (Code::BalanceExhausted, RP(100_000), 2_000));
}

#[tokio::test]
async fn money_3_2_a_lowered_limit_stands_in_the_row_beside_the_asked_one() {
    let db = Db::shop().await;
    let held = db.hold(output(128_000)).await;
    assert_eq!((held.limit, held.asked, held.is_lowered()), (16_666, 128_000, true));
    let limits: (i64, i64) = db
        .read(|c| Ok(c.query_row("SELECT limit_asked, limit_sent FROM requests", (), |r| Ok((r.get(0)?, r.get(1)?)))?))
        .await;
    assert_eq!(limits, (128_000, 16_666));
    let why = "SELECT limit_left, limit_by_key FROM requests ORDER BY id DESC LIMIT 1";
    let why: (Option<i64>, Option<bool>) =
        db.read(move |c| Ok(c.query_row(why, (), |r| Ok((r.get(0)?, r.get(1)?)))?)).await;
    assert_eq!(why, (Some(held.left.get()), Some(held.key_was_smaller)), "the receipt says what was left");
    db.settle(used(held.request, 10)).await;
    db.hold(output(100)).await;
    assert_eq!(db.one::<Option<i64>>("SELECT limit_left FROM requests ORDER BY id DESC LIMIT 1").await, None);
}

#[tokio::test]
async fn money_3_2_a_request_without_output_has_no_limit() {
    let db = Db::shop().await;
    db.hold(Ask { input: RP(5), output_rate: 0, asked: 0, floor: 0 }).await;
    assert_eq!(db.one::<Option<i64>>("SELECT coalesce(limit_asked, limit_sent) FROM requests").await, None);
}

/// Leaves behind an answer whose limit was lowered to 16 666 and that ended with this reason.
async fn cut(db: &Db, reason: &str) {
    let held = db.hold(output(128_000)).await;
    assert!(held.is_lowered());
    let settle = Settle { stop_reason: Some(reason.to_owned()), ..used(held.request, 10) };
    db.settle(settle).await;
}

#[tokio::test]
async fn money_3_2_never_twice_in_a_row() {
    for reason in ["max_tokens", "length", "max_output_tokens"] {
        let db = Db::shop().await;
        cut(&db, reason).await;
        db.clock.advance(Duration::from_secs(119));
        let refusal = short(db.refusal(output(128_000)).await);
        assert_eq!((refusal.code, refusal.cut_at, refusal.left), (Code::KeyCap, Some(16_666), RP(49_990)));
        // What fits completely is served: only a limit that would be lowered again is refused.
        db.hold(output(8_000)).await;
        db.is_sound().await;
    }
}

#[tokio::test]
async fn money_3_2_never_twice_in_a_row_names_the_balance_when_that_is_the_smaller_side() {
    let db = Db::shop().await;
    db.write(|tx| ledger::set_cap(tx, KeyId(1), RP(900_000), CapPeriod::Total, tx.now())).await;
    let held = db.hold(output(128_000)).await;
    db.settle(Settle { stop_reason: Some("length".to_owned()), ..used(held.request, 10) }).await;
    let refusal = short(db.refusal(output(128_000)).await);
    assert_eq!((refusal.code, refusal.cut_at), (Code::BalanceExhausted, Some(held.limit)));
}

/// Money that other keys hold is not there for this one, however much room its own cap has.
#[tokio::test]
async fn money_3_2_a_lowered_limit_names_the_side_that_really_has_less_left() {
    let db = Db::shop().await;
    // Credit of Rp 100.000, of which another key holds Rp 90.000. This one has its whole cap of Rp 50.000.
    let other = db.write(|tx| key(tx, UserId(1), RP(95_000), CapPeriod::Total)).await;
    let running = db.write(move |tx| ledger::reserve(tx, &ledger::Reserve { key: other, ..want(whole(90_000)) })).await;
    assert!(matches!(running, Admission::Reserved(_)));
    let held = db.hold(output(128_000)).await;
    assert_eq!((held.left, held.is_lowered(), held.key_was_smaller), (RP(10_000), true, false));
    assert!(!db.one::<bool>("SELECT limit_by_key FROM requests ORDER BY id DESC LIMIT 1").await);
    db.settle(Settle { stop_reason: Some("length".to_owned()), ..used(held.request, 10) }).await;
    let refusal = short(db.refusal(output(128_000)).await);
    assert_eq!((refusal.code, refusal.cut_at), (Code::BalanceExhausted, Some(held.limit)));
}

#[tokio::test]
async fn money_3_2_after_two_minutes_a_limit_may_be_lowered_again() {
    let db = Db::shop().await;
    cut(&db, "max_tokens").await;
    db.clock.advance(Duration::from_secs(120));
    assert!(db.hold(output(128_000)).await.is_lowered());
}

#[tokio::test]
async fn money_3_2_only_the_newest_finished_answer_of_this_key_counts() {
    // Another reason: the model had said everything.
    let db = Db::shop().await;
    cut(&db, "end_turn").await;
    assert!(db.hold(output(128_000)).await.is_lowered());

    // A newer answer that was not cut.
    let db = Db::shop().await;
    cut(&db, "max_tokens").await;
    db.clock.advance(Duration::from_secs(1));
    db.request(10).await;
    assert!(db.hold(output(128_000)).await.is_lowered());

    // Another key of the same customer.
    let db = Db::shop().await;
    cut(&db, "max_tokens").await;
    let other = db.write(|tx| key(tx, UserId(1), RP(50_000), CapPeriod::Total)).await;
    let got = db.write(move |tx| ledger::reserve(tx, &ledger::Reserve { key: other, ..want(output(128_000)) })).await;
    assert!(matches!(got, Admission::Reserved(_)), "{got:?}");

    // One that ended at the limit it had asked for was not cut for money.
    let db = Db::shop().await;
    let held = db.hold(output(100)).await;
    db.settle(Settle { stop_reason: Some("max_tokens".to_owned()), ..used(held.request, 100) }).await;
    assert!(db.hold(output(128_000)).await.is_lowered());
}

#[tokio::test]
async fn money_3_2_the_newest_answer_is_the_one_that_ended_last_not_the_one_that_began_last() {
    let db = Db::shop().await;
    let first = db.hold(output(128_000)).await;
    db.clock.advance(Duration::from_secs(1));
    let second = db.hold(output(10)).await;
    db.clock.advance(Duration::from_secs(1));
    db.spend(second.request, 10).await;
    db.clock.advance(Duration::from_secs(1));
    db.settle(Settle { stop_reason: Some("max_tokens".to_owned()), ..used(first.request, 10) }).await;
    assert_eq!(short(db.refusal(output(128_000)).await).cut_at, Some(first.limit));
}

#[tokio::test]
async fn money_3_2_what_cannot_start_anything_is_refused_before_the_body_without_a_write() {
    let db = Db::shop().await;
    let look = async |db: &Db| db.read(|c| ledger::can_start(c, KeyId(1))).await.map(|r| r.code());
    assert_eq!(look(&db).await, None);
    let changes = db.one::<i64>("SELECT total_changes()").await;

    // Everything is held: another request may work in a moment.
    let held = db.hold(Ask { input: RP(50_000), output_rate: 0, asked: 0, floor: 0 }).await;
    assert_eq!(look(&db).await, Some(Code::CreditReserved));
    // Less than Rp 1 of the cap is left.
    db.settle(Settle {
        usage: blance_money::Usage { input: 50_000, ..Default::default() },
        ..Settle::new(held.request, Ending::Ok)
    })
    .await;
    assert_eq!(look(&db).await, Some(Code::KeyCap));
    // Less than Rp 1 of the balance is left.
    db.write(|tx| ledger::set_cap(tx, KeyId(1), RP(500_000), CapPeriod::Total, tx.now())).await;
    assert_eq!(look(&db).await, None);
    let held = db.hold(Ask { input: RP(50_000), output_rate: 0, asked: 0, floor: 0 }).await;
    db.settle(Settle {
        usage: blance_money::Usage { input: 50_000, ..Default::default() },
        ..Settle::new(held.request, Ending::Ok)
    })
    .await;
    assert_eq!(look(&db).await, Some(Code::BalanceExhausted));
    // Key and account that are not active, and a key that does not exist.
    db.sql("UPDATE api_keys SET state = 'paused' WHERE id = 1").await;
    assert_eq!(look(&db).await, Some(Code::KeyPaused));
    db.sql("UPDATE users SET state = 'frozen' WHERE id = 1").await;
    assert_eq!(look(&db).await, Some(Code::AccountOnHold));
    assert_eq!(db.read(|c| ledger::can_start(c, KeyId(77))).await.map(|r| r.code()), Some(Code::InvalidApiKey));
    assert_eq!(db.one::<i64>("SELECT total_changes()").await, changes, "a reader never changes anything");
}

/// 3.2: when other keys hold the balance, the key's own cap is not what is in the way.
#[tokio::test]
async fn money_3_2_a_cut_answer_does_not_blame_a_cap_that_is_not_used() {
    let db = Db::shop().await;
    // Balance 100.000. Key 1: cap 50.000. Key 2: cap 100.000 holds 95.000.
    let second = db.write(|tx| key(tx, UserId(1), RP(100_000), CapPeriod::Total)).await;
    db.write(move |tx| ledger::reserve(tx, &ledger::Reserve { key: second, ..want(whole(95_000)) })).await;
    let first = db.hold(output(32_000)).await;
    assert_eq!((first.limit, first.left), (5_000, RP(5_000)));
    db.settle(Settle { stop_reason: Some("max_tokens".into()), ..used(first.request, 10) }).await;
    let short = short(db.refusal(output(32_000)).await);
    assert_eq!((short.code, short.cut_at), (Code::BalanceExhausted, Some(5_000)));
    let key = db.key().await;
    assert_eq!(key.state, KeyState::Working, "spent {:?} of {:?}", key.spent, key.cap);
    assert_eq!(db.one::<i64>("SELECT count(*) FROM outbox").await, 0);
}
