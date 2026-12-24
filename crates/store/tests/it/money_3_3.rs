//! The life of a hold: reserve, resize, settle, and what happens when a server dies.

use std::collections::HashSet;
use std::time::Duration;

use blance_common::{Id, KeyId, ModelId, Ms, PriceId, ProviderId, RequestId, UserId};
use blance_money::{Ask, MAX_AMOUNT, Micros, Usage};
use blance_shapes::{CapPeriod, Code, Live, RequestState};
use blance_store::ledger::{self, Admission, Bill, Ending, Outcome, Refusal, Resized, Settle};
use blance_store::{Admitted, StoreError};

use crate::common::*;

type Row = (String, Micros, Micros, Micros, Micros, Micros);

/// state, cost, absorbed, provider_cost, hold_first, hold_last
async fn row(db: &Db, id: RequestId) -> Row {
    db.read(move |c| {
        let sql = "SELECT state, cost, absorbed, provider_cost, hold_first, hold_last FROM requests WHERE id = ?1";
        Ok(c.query_row(sql, [id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)))?)
    })
    .await
}

/// requests, failed, cost, absorbed of all hours together
async fn hours(db: &Db) -> (i64, i64, Micros, Micros) {
    db.read(|c| {
        let sql = "SELECT sum(requests), sum(failed), sum(cost), sum(absorbed) FROM usage_hours";
        Ok(c.query_row(sql, (), |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?)
    })
    .await
}

async fn alerts(db: &Db) -> i64 {
    db.one("SELECT count(*) FROM outbox WHERE kind = 'oddity' AND channel = 'telegram_ops'").await
}

#[tokio::test]
async fn money_3_3_reserve_holds_on_both_sides_and_writes_the_request() {
    let db = Db::shop().await;
    let held = db.hold(output(500)).await;
    assert_eq!((db.wallet().await.held, db.key().await.held), (RP(500), RP(500)));
    let (state, started, created, used): (String, Ms, Ms, Ms) = db
        .read(|c| {
            let sql = "SELECT r.state, r.started_at, h.created_at, k.last_used_at
                       FROM requests r JOIN holds h ON h.request_id = r.id JOIN api_keys k ON k.id = r.key_id";
            Ok(c.query_row(sql, (), |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?)
        })
        .await;
    assert_eq!(state, "running");
    assert_eq!((started, created, used), (held.started_at, held.started_at, held.started_at));
    assert_eq!(db.one::<String>("SELECT instance FROM holds").await, db.store.instance());
    db.is_sound().await;
}

#[tokio::test]
async fn money_3_3_reserve_checks_account_and_key_again() {
    let db = Db::shop().await;
    for (change, code) in [
        ("UPDATE api_keys SET state = 'paused' WHERE id = 1", Code::KeyPaused),
        ("UPDATE api_keys SET state = 'blocked' WHERE id = 1", Code::KeyBlocked),
        ("UPDATE api_keys SET state = 'active', expires_at = 1798009200000 WHERE id = 1", Code::KeyExpired),
        ("UPDATE users SET state = 'frozen' WHERE id = 1", Code::AccountOnHold),
        ("UPDATE users SET state = 'closing' WHERE id = 1", Code::AccountOnHold),
        (
            "UPDATE api_keys SET state = 'deleted', secret_enc = NULL, lookup_hash = NULL WHERE id = 1",
            Code::InvalidApiKey,
        ),
    ] {
        db.sql(change).await;
        assert_eq!(db.refusal(output(1)).await.code(), code, "{change}");
    }
    let unknown = db.write(|tx| ledger::reserve(tx, &ledger::Reserve { key: KeyId(9), ..want(output(1)) })).await;
    assert!(matches!(unknown, Admission::Refused(r) if r.code() == Code::InvalidApiKey));
    assert_eq!(db.one::<i64>("SELECT count(*) FROM requests").await, 0);
}

#[tokio::test]
async fn money_3_3_a_key_works_until_the_very_moment_it_expires() {
    let db = Db::shop().await;
    db.sql("UPDATE api_keys SET expires_at = 1798009200001 WHERE id = 1").await;
    db.hold(output(1)).await;
    db.clock.advance(Duration::from_millis(1));
    assert_eq!(db.refusal(output(1)).await.code(), Code::KeyExpired);
}

#[tokio::test]
async fn money_3_3_resize_lowers_the_hold_to_the_real_input() {
    let db = Db::shop().await;
    let held = db.hold(output(8_000)).await;
    let resize = async |amount| db.write(move |tx| ledger::resize(tx, held.request, amount)).await;
    assert_eq!(resize(RP(2_000)).await, Resized::Done { hold: RP(2_000) });
    assert_eq!((db.wallet().await.held, db.key().await.held), (RP(2_000), RP(2_000)));
    let (_, _, _, _, first, last) = row(&db, held.request).await;
    assert_eq!((first, last), (RP(8_000), RP(2_000)));
    // Less than 20 % or Rp 50 away: not worth a change.
    assert_eq!(resize(RP(1_700)).await, Resized::Kept { hold: RP(2_000) });
    db.is_sound().await;
}

#[tokio::test]
async fn money_3_3_resize_raises_the_hold_when_key_and_balance_have_room() {
    let db = Db::shop().await;
    let held = db.hold(output(8_000)).await;
    let raised = db.write(move |tx| ledger::resize(tx, held.request, RP(50_000))).await;
    assert_eq!(raised, Resized::Done { hold: RP(50_000) });
    let more = db.write(move |tx| ledger::resize(tx, held.request, RP(90_000))).await;
    assert_eq!(more, Resized::NoRoom { hold: RP(50_000), room: Micros::ZERO });
    // The balance as the smaller side.
    db.write(|tx| ledger::set_cap(tx, KeyId(1), RP(900_000), CapPeriod::Total, tx.now())).await;
    let more = db.write(move |tx| ledger::resize(tx, held.request, RP(100_001))).await;
    assert_eq!(more, Resized::NoRoom { hold: RP(50_000), room: RP(50_000) });
    let more = db.write(move |tx| ledger::resize(tx, held.request, RP(100_000))).await;
    assert_eq!(more, Resized::Done { hold: RP(100_000) });
    db.is_sound().await;
}

#[tokio::test]
async fn money_3_3_a_raise_that_does_not_fit_ends_the_request_in_the_same_transaction() {
    let db = Db::shop().await;
    let held = db.hold(output(8_000)).await;
    // The provider reports 70 000 tokens of input where 8 000 were bounded.
    let settled = db
        .write(move |tx| {
            let real = Usage { input: 70_000, ..Usage::default() };
            let resized = ledger::resize(tx, held.request, RP(78_000))?;
            assert_eq!(resized, Resized::NoRoom { hold: RP(8_000), room: RP(42_000) });
            ledger::settle(
                tx,
                &Settle {
                    usage: real,
                    bill: Bill::Us,
                    error_code: Some(Code::InputLarger.as_str().to_owned()),
                    http_status: Some(402),
                    ..Settle::new(held.request, Ending::Stopped)
                },
            )
        })
        .await;
    assert_eq!((settled.cost, settled.absorbed), (Micros::ZERO, RP(70_000)));
    assert_eq!(db.wallet().await.balance, RP(100_000), "the customer pays nothing");
    assert!(db.wallet().await.strict_bound);
    let (state, cost, absorbed, ours, _, _) = row(&db, held.request).await;
    assert_eq!((state.as_str(), cost, absorbed), ("stopped", Micros::ZERO, RP(70_000)));
    assert_eq!(ours, Micros::new(70_000 * 500_000), "what the provider charges us");
    assert_eq!(db.one::<String>("SELECT error_code FROM requests").await, "input_larger_than_reserved");
    db.is_sound().await;
}

#[tokio::test]
async fn money_3_3_settle_charges_the_real_cost_and_frees_the_rest() {
    let db = Db::shop().await;
    let held = db.hold(output(8_000)).await;
    let usage = Usage { input: 100, write_5m: 10, write_1h: 20, read: 30, output: 200, thinking: 150 };
    let settled = db
        .settle(Settle {
            usage,
            http_status: Some(200),
            stop_reason: Some("end_turn".to_owned()),
            first_byte_at: Some(held.started_at),
            core_us: Some(740),
            upstream_id: Some("msg_1".to_owned()),
            ..Settle::new(held.request, Ending::Ok)
        })
        .await;
    assert_eq!((settled.outcome, settled.cost, settled.absorbed), (Outcome::Closed, RP(360), Micros::ZERO));
    assert_eq!((settled.balance, settled.key_left, settled.hold), (RP(99_640), RP(49_640), RP(8_000)));
    let (wallet, key) = (db.wallet().await, db.key().await);
    assert_eq!((wallet.balance, wallet.held), (RP(99_640), Micros::ZERO));
    assert_eq!((key.spent, key.held, key.spent_ever), (RP(360), Micros::ZERO, RP(360)));
    let tokens: (i64, i64, i64, i64, i64, i64) = db
        .read(|c| {
            let sql = "SELECT tokens_plain, tokens_write_5m, tokens_write_1h, tokens_read, tokens_out, tokens_thinking
                       FROM requests";
            Ok(c.query_row(sql, (), |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)))?)
        })
        .await;
    assert_eq!(tokens, (100, 10, 20, 30, 200, 150));
    let hour: (i64, i64, i64) = db
        .read(|c| {
            let sql = "SELECT tokens_in, tokens_read, tokens_out FROM usage_hours";
            Ok(c.query_row(sql, (), |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?)
        })
        .await;
    assert_eq!(hour, (160, 30, 200), "all input, cache included");
    db.is_sound().await;
}

#[tokio::test]
async fn money_3_3_settle_runs_exactly_once() {
    let db = Db::shop().await;
    let held = db.hold(output(500)).await;
    assert_eq!(db.spend(held.request, 120).await.outcome, Outcome::Closed);
    let again = db.spend(held.request, 400).await;
    assert_eq!((again.outcome, again.cost), (Outcome::Nothing, RP(120)), "the first answer again");
    assert_eq!(db.wallet().await.balance, RP(99_880));
    assert_eq!(hours(&db).await, (1, 0, RP(120), Micros::ZERO));
    let unknown = db.store.write(|tx| ledger::settle(tx, &Settle::new(RequestId(77), Ending::Ok))).await;
    assert!(matches!(unknown, Err(StoreError::NotFound(_))));
}

#[tokio::test]
async fn money_3_3_a_cost_above_the_hold_raises_the_hold_as_far_as_there_is_room() {
    let db = Db::shop().await;
    let held = db.hold(output(1_000)).await;
    // The limit was 1 000, and up to 1 024 tokens more are believed.
    let settled = db.spend(held.request, 1_900).await;
    assert_eq!((settled.cost, settled.absorbed, settled.hold), (RP(1_900), Micros::ZERO, RP(1_900)));
    let (_, cost, _, _, first, last) = row(&db, held.request).await;
    assert_eq!((cost, first, last), (RP(1_900), RP(1_000), RP(1_900)));
    assert!(!db.wallet().await.strict_bound);
    db.is_sound().await;
}

#[tokio::test]
async fn money_3_3_what_does_not_fit_is_our_loss_and_the_next_request_is_counted_first() {
    let db = Db::shop().await;
    let first = db.hold(whole(49_500)).await;
    let second = db.hold(output(100)).await;
    // The key has Rp 400 beyond what is held. The real cost is Rp 1.000 above the hold.
    let settled = db.spend(second.request, 1_100).await;
    assert_eq!((settled.cost, settled.absorbed), (RP(500), RP(600)));
    let wallet = db.wallet().await;
    assert!(wallet.strict_bound);
    assert_eq!(wallet.held, RP(49_500), "the other request keeps its hold");
    assert_eq!(hours(&db).await, (1, 0, RP(500), RP(600)));
    db.spend(first.request, 49_500).await;
    let key = db.key().await;
    assert_eq!((key.spent, key.left), (RP(50_000), Micros::ZERO));
    db.is_sound().await;
}

#[tokio::test]
async fn money_3_3_room_is_never_below_zero_after_the_cap_was_lowered() {
    let db = Db::shop().await;
    let held = db.hold(output(1_000)).await;
    db.write(|tx| ledger::set_cap(tx, KeyId(1), RP(200), CapPeriod::Total, tx.now())).await;
    let raise = db.write(move |tx| ledger::resize(tx, held.request, RP(5_000))).await;
    assert_eq!(raise, Resized::NoRoom { hold: RP(1_000), room: Micros::ZERO });
    // What was reserved may still be charged: it was promised to us when the cap was higher.
    let settled = db.spend(held.request, 1_500).await;
    assert_eq!((settled.cost, settled.absorbed, settled.key_left), (RP(1_000), RP(500), Micros::ZERO));
    db.is_sound().await;
}

#[tokio::test]
async fn an_answer_that_never_came_counts_as_failed_whatever_word_its_state_has() {
    let db = Db::shop().await;
    for (ending, bill, code, failed) in [
        (Ending::Failed, Bill::Customer, Some("provider_busy"), true),
        (Ending::Stopped, Bill::Us, Some("input_larger_than_reserved"), true),
        (Ending::Stopped, Bill::Customer, Some("request_timeout"), false),
        (Ending::Left, Bill::Nobody, None, false),
        (Ending::Ok, Bill::Nobody, None, false),
    ] {
        let held = db.hold(output(10)).await;
        let error_code = code.map(str::to_owned);
        db.settle(Settle { ending, bill, error_code, ..used(held.request, 10) }).await;
        assert!(db.one("SELECT sum(requests) = (SELECT count(*) FROM requests) FROM usage_hours").await);
        let count = db.one::<i64>("SELECT sum(failed) FROM usage_hours").await;
        db.sql("UPDATE usage_hours SET failed = 0").await;
        assert_eq!(count == 1, failed, "{ending:?} {bill:?} {code:?}");
    }
}

#[tokio::test]
async fn money_3_3_the_strict_bound_ends_after_30_days_without_a_loss_or_by_an_operator() {
    let db = Db::shop().await;
    let held = db.hold(output(10)).await;
    db.settle(Settle { bill: Bill::Us, ..used(held.request, 10) }).await;
    let strict = async |db: &Db| db.wallet().await.strict_bound;
    assert!(strict(&db).await);
    db.clock.advance(DAY * 29);
    blance_store::purge::run(&db.store).await.unwrap();
    assert!(strict(&db).await);
    db.clock.advance(DAY * 2);
    let purged = blance_store::purge::run(&db.store).await.unwrap();
    assert!(!strict(&db).await);
    assert!(purged.contains(&("strict_bound", 1)), "{purged:?}");
    // An operator can only end it.
    db.write(|tx| ledger::set_strict(tx, UserId(1), true)).await;
    assert!(!strict(&db).await);
    let held = db.hold(output(10)).await;
    db.settle(Settle { bill: Bill::Us, ..used(held.request, 10) }).await;
    db.write(|tx| ledger::set_strict(tx, UserId(1), true)).await;
    assert!(strict(&db).await, "the form was sent with the switch as it was");
    db.write(|tx| ledger::set_strict(tx, UserId(1), false)).await;
    assert!(!strict(&db).await);
}

#[tokio::test]
async fn money_3_3_every_ending_costs_what_the_table_says() {
    // Every token costs us half of what the customer pays.
    for (ending, bill, state, cost, tokens, our_cost) in [
        (Ending::Ok, Bill::Customer, "ok", 300, 300, 150),
        (Ending::Cut, Bill::Customer, "cut", 300, 300, 150),
        (Ending::Left, Bill::Customer, "left", 300, 300, 150),
        (Ending::Stopped, Bill::Customer, "stopped", 300, 300, 150),
        // An answer that never came is free, whatever was counted. The provider may have worked all the same.
        (Ending::Failed, Bill::Customer, "failed", 0, 0, 150),
        // A refusal that the provider does not bill: free, but its tokens are written down.
        (Ending::Ok, Bill::Nobody, "ok", 0, 300, 0),
    ] {
        let db = Db::shop().await;
        let held = db.hold(output(500)).await;
        let settled = db.settle(Settle { bill, estimated: true, ..Settle { ending, ..used(held.request, 300) } }).await;
        assert_eq!((settled.cost, settled.absorbed), (RP(cost), Micros::ZERO), "{state}");
        let (was, _, _, ours, _, _) = row(&db, held.request).await;
        assert_eq!((was.as_str(), ours), (state, RP(our_cost)));
        assert_eq!(db.one::<Micros>("SELECT provider_cost FROM usage_hours").await, ours);
        assert_eq!(db.one::<i64>("SELECT tokens_out FROM requests").await, tokens);
        assert_eq!(db.one::<i64>("SELECT failed FROM usage_hours").await, i64::from(state == "failed"));
        assert!(db.one::<bool>("SELECT estimated FROM requests").await);
        db.is_sound().await;
    }
}

#[tokio::test]
async fn money_3_3_settle_never_fails_because_of_numbers() {
    let db = Db::shop().await;
    let held = db.hold(output(500)).await;
    let absurd = Usage {
        input: u64::MAX,
        write_5m: u64::MAX,
        write_1h: u64::MAX,
        read: u64::MAX,
        output: u64::MAX,
        thinking: u64::MAX,
    };
    // Clamped to the model's context of 1 000 000 and to the limit and 1 024: Rp 1.001.524 at Rp 1 a token.
    let settled = db.settle(Settle { usage: absurd, ..Settle::new(held.request, Ending::Ok) }).await;
    assert_eq!((settled.cost, settled.absorbed), (RP(50_000), RP(951_524)));
    let (read, output): (i64, i64) = db
        .read(|c| Ok(c.query_row("SELECT tokens_read, tokens_out FROM requests", (), |r| Ok((r.get(0)?, r.get(1)?)))?))
        .await;
    assert_eq!((read, output), (1_000_000, 1_524));
    db.is_sound().await;
}

#[tokio::test]
async fn money_3_3_a_sum_that_cannot_be_true_charges_the_hold_and_tells_the_operators() {
    let db = Db::shop().await;
    // A price typed with twelve zeros too many.
    db.sql(
        "INSERT INTO prices (id, model_id, starts_at, input, output, write_5m, write_1h, read, created_at, created_by)
         VALUES (9, 1, 1, 0, 9000000000000000000, 0, 0, 0, 0, 'test')",
    )
    .await;
    let reserve = ledger::Reserve { price: PriceId(9), ..want(output(500)) };
    let Admission::Reserved(held) = db.write(move |tx| ledger::reserve(tx, &reserve)).await else { panic!() };
    let settled = db.spend(held.request, 400).await;
    assert_eq!((settled.cost, settled.absorbed), (RP(500), Micros::ZERO));
    assert_eq!(alerts(&db).await, 1);
    db.is_sound().await;
}

#[tokio::test]
async fn money_3_3_parts_that_are_priced_one_by_one_never_cost_less_than_the_whole() {
    let db = Db::shop().await;
    let ask = Ask { input: RP(1_000), ..output(1_000) };
    let step = |input| Usage { input, output: 10, ..Usage::default() };
    // Two parts below the long limit of 1 000 tokens cost less than their sum above it.
    for (parts, usage, cost) in [
        (vec![], step(900), 900 * 1_000 + 10 * 5_000),
        (vec![step(900), step(900)], step(900), 2 * (900 * 1_000 + 10 * 5_000)),
        (vec![step(10)], step(900), 900 * 1_000 + 10 * 5_000),
        (vec![step(1_100)], step(900), 1_100 * 4_000 + 10 * 20_000),
    ] {
        let held = db.write(move |tx| ledger::reserve(tx, &want_model(LONG, ask))).await;
        let Admission::Reserved(held) = held else { panic!("{held:?}") };
        let settled = db.settle(Settle { usage, parts, ..Settle::new(held.request, Ending::Ok) }).await;
        assert_eq!(settled.cost, Micros::new(cost));
    }
    db.is_sound().await;
}

#[tokio::test]
async fn money_3_3_the_long_price_is_written_down() {
    let db = Db::shop().await;
    for (input, long) in [(1_000, false), (1_001, true)] {
        let ask = Ask { input: RP(1_000), ..output(1_000) };
        let held = db.write(move |tx| ledger::reserve(tx, &want_model(LONG, ask))).await;
        let Admission::Reserved(held) = held else { panic!("{held:?}") };
        let usage = Usage { input, ..Usage::default() };
        db.settle(Settle { usage, ..Settle::new(held.request, Ending::Ok) }).await;
        assert_eq!(db.one::<bool>("SELECT long_price FROM requests ORDER BY id DESC LIMIT 1").await, long);
    }
}

#[tokio::test]
async fn money_3_3_the_next_request_always_comes_after_the_settlement_that_was_handed_over_before_it() {
    let db = Db::shop().await;
    // The key pays for one of these at a time.
    for _ in 0..50 {
        let slot = db.store.slot().unwrap();
        let Admitted::Running(running) = db.store.reserve(slot, want(whole(50_000))).await.unwrap() else {
            panic!("the settlement before was overtaken")
        };
        // Nobody waits for it.
        drop(running.settle(used(running_request(&db).await, 0)));
    }
    db.is_sound().await;
}

async fn running_request(db: &Db) -> RequestId {
    db.one("SELECT max(request_id) FROM holds").await
}

#[tokio::test]
async fn money_3_3_a_hold_of_a_dead_server_is_released_free_of_charge() {
    let db = Db::shop().await;
    let held = db.hold(output(8_000)).await;
    let instance = db.store.instance().to_owned();
    // Never its own.
    let own = instance.clone();
    assert_eq!(db.write(move |tx| ledger::release_lost(tx, &own)).await, 0);
    assert_eq!(db.wallet().await.held, RP(8_000));

    let other = db.second();
    assert_eq!(other.write(move |tx| ledger::release_lost(tx, &instance)).await, 1);
    let (state, cost, absorbed, _, first, last) = row(&db, held.request).await;
    assert_eq!((state.as_str(), cost, absorbed), ("lost", Micros::ZERO, Micros::ZERO));
    assert_eq!((first, last), (RP(8_000), RP(8_000)));
    assert_eq!((db.wallet().await.held, db.key().await.held), (Micros::ZERO, Micros::ZERO));
    assert_eq!(hours(&db).await, (1, 1, Micros::ZERO, Micros::ZERO));
    db.is_sound().await;
}

#[tokio::test]
async fn money_3_3_holds_are_released_in_portions_of_500() {
    let db = Db::shop().await;
    db.write(|tx| {
        for _ in 0..1_100 {
            assert!(matches!(ledger::reserve(tx, &want(output(1)))?, Admission::Reserved(_)));
        }
        Ok(())
    })
    .await;
    let (other, instance) = (db.second(), db.store.instance().to_owned());
    for portion in [500, 500, 100, 0] {
        let instance = instance.clone();
        assert_eq!(other.write(move |tx| ledger::release_lost(tx, &instance)).await, portion);
    }
    db.is_sound().await;
}

#[tokio::test]
async fn money_3_3_a_hold_without_a_lease_counts_as_dead() {
    let db = Db::shop().await;
    db.hold(output(8_000)).await;
    let other = db.second();
    assert_eq!(other.store.release_lost().await.unwrap(), 1);
    assert_eq!(db.wallet().await.held, Micros::ZERO);
}

#[tokio::test]
async fn money_3_3_a_server_with_a_lease_is_left_alone_however_late_its_clock_says_it_is() {
    let db = Db::shop().await;
    db.store.go_live("blue").await.unwrap();
    db.hold(output(8_000)).await;
    let other = db.second();
    // Wall time decides nothing: a day later `until` is long past, and nobody has looked at it for 45 s.
    db.clock.advance(DAY);
    assert_eq!(other.store.release_lost().await.unwrap(), 0);
    assert_eq!(db.wallet().await.held, RP(8_000));
    let (instance, until): (String, Ms) =
        db.read(|c| Ok(c.query_row("SELECT holder, until FROM leases", (), |r| Ok((r.get(0)?, r.get(1)?)))?)).await;
    assert_eq!(instance, db.store.instance());
    assert_eq!(until, db.store.now().minus(DAY).plus(Duration::from_secs(30)));
}

#[tokio::test]
async fn money_3_3_a_late_settlement_still_counts() {
    let db = Db::shop().await;
    let held = db.hold(output(8_000)).await;
    let (other, instance) = (db.second(), db.store.instance().to_owned());
    other.write(move |tx| ledger::release_lost(tx, &instance)).await;
    // The same money is spent by somebody else in the meantime, all but Rp 300 of it.
    other.write(|tx| ledger::set_cap(tx, KeyId(1), RP(400), CapPeriod::Total, tx.now())).await;
    let used_by_another = other.hold(output(100)).await;
    other.spend(used_by_another.request, 100).await;

    // Its server was alive after all, and it had tried a second provider.
    let settle = Settle { provider: Some(ProviderId(2)), ..used(held.request, 1_000) };
    let settled = db.settle(settle).await;
    assert_eq!((settled.outcome, settled.cost, settled.absorbed), (Outcome::Late, RP(300), RP(700)));
    let (state, cost, absorbed, _, first, last) = row(&db, held.request).await;
    assert_eq!((state.as_str(), cost, absorbed), ("ok", RP(300), RP(700)));
    assert_eq!((first, last), (RP(8_000), RP(8_000)), "hold_last = max(hold_last, charge)");
    assert_eq!(hours(&db).await, (2, 0, RP(400), RP(700)), "one is taken off `failed`");
    assert_eq!(alerts(&db).await, 1);
    db.is_sound().await;
    // In any other state settle does nothing.
    assert_eq!(db.spend(held.request, 1_000).await.outcome, Outcome::Nothing);
    db.is_sound().await;
}

#[tokio::test]
async fn money_3_3_a_late_failure_stays_a_failure() {
    let db = Db::shop().await;
    let held = db.hold(output(8_000)).await;
    let (other, instance) = (db.second(), db.store.instance().to_owned());
    other.write(move |tx| ledger::release_lost(tx, &instance)).await;
    let settled = db.settle(Settle::new(held.request, Ending::Failed)).await;
    assert_eq!((settled.outcome, settled.cost), (Outcome::Late, Micros::ZERO));
    assert_eq!(hours(&db).await, (1, 1, Micros::ZERO, Micros::ZERO));
    assert_eq!(row(&db, held.request).await.0, "failed");
    db.is_sound().await;
}

#[tokio::test]
async fn money_3_3_a_hold_that_nobody_looks_after_is_closed_with_an_alert() {
    let db = Db::shop().await;
    let running = db.hold(output(100)).await;
    let forgotten = db.hold(output(200)).await;
    db.clock.advance(Duration::from_secs(61));
    let young = db.hold(output(400)).await;
    let released = db.store.release_forgotten(HashSet::from([running.request])).await.unwrap();
    assert_eq!(released, [forgotten.id]);
    assert_eq!(db.wallet().await.held, RP(500));
    assert_eq!(row(&db, forgotten.request).await.0, "lost");
    assert_eq!(row(&db, young.request).await.0, "running", "it may only just have started");
    assert_eq!(alerts(&db).await, 1);
    db.is_sound().await;
}

#[tokio::test]
async fn money_3_3_a_caller_that_goes_away_leaves_no_hold_behind() {
    let db = Db::shop().await;
    for round in 0..40u32 {
        let slot = db.store.slot().unwrap();
        let reserve = db.store.reserve(slot, want(output(1_000)));
        // Dropped before it was queued, while the commit was on its way, or after the answer.
        if let Ok(admitted) = tokio::time::timeout(Duration::from_micros(u64::from(round) * 20), reserve).await {
            drop(admitted.unwrap());
        }
    }
    eventually("every hold is released", async || db.wallet().await.held.is_zero()).await;
    eventually("every slot is free", async || db.store.unsettled() == 0).await;
    let left = db.one::<i64>("SELECT count(*) FROM requests WHERE state <> 'left' OR cost <> 0").await;
    assert_eq!(left, 0);
    db.is_sound().await;
}

#[tokio::test]
async fn money_3_3_a_waiting_settlement_is_not_taken_for_forgotten() {
    let db = Db::shop().await;
    let slot = db.store.slot().unwrap();
    let Admitted::Running(running) = db.store.reserve(slot, want(output(100))).await.unwrap() else { panic!() };
    db.clock.advance(Duration::from_secs(120));
    let settling = running.settle(Settle::new(RequestId(0), Ending::Ok));
    assert!(db.store.release_forgotten(HashSet::new()).await.unwrap().is_empty());
    assert_eq!(settling.await.unwrap().outcome, Outcome::Closed);
}

#[tokio::test]
async fn money_3_3_live_views_see_a_request_from_its_hold_to_its_cost() {
    let db = Db::shop().await;
    let (facts, mut live) = db.store.listen(UserId(1)).await.unwrap();
    assert_eq!((facts.balance.balance_idr_micro, facts.balance.running_requests), (RP(100_000), 0));
    assert_eq!((facts.keys.len(), facts.running.len()), (1, 0));
    let held = db.hold(output(500)).await;
    let Live::Admitted { request } = &*live.next().await.unwrap() else { panic!() };
    assert_eq!((request.id, request.cost_idr_micro, request.state), (held.id, RP(500), RequestState::Running));
    assert_eq!((request.model.as_str(), request.key_name.as_str()), ("plain", "my-app"));
    let Live::Balance { balance } = &*live.next().await.unwrap() else { panic!() };
    assert_eq!((balance.held_idr_micro, balance.free_idr_micro, balance.running_requests), (RP(500), RP(99_500), 1));
    let Live::KeyState { key } = &*live.next().await.unwrap() else { panic!() };
    assert_eq!(key.held_idr_micro, RP(500), "the first request of a key changes its state");
    db.clock.advance(Duration::from_millis(1_300));
    db.spend(held.request, 120).await;
    let Live::Settled { request } = &*live.next().await.unwrap() else { panic!() };
    assert_eq!((request.cost_idr_micro, request.held_idr_micro, request.total_ms), (RP(120), RP(500), Some(1_300)));
    assert!(matches!(&*live.next().await.unwrap(), Live::Balance { balance } if balance.held_idr_micro.is_zero()));
}

#[tokio::test]
async fn money_3_3_sixty_four_parallel_requests_never_pass_what_is_there() {
    // Room for three on the key, then for five on the balance.
    for (cap, balance, fit, code) in [(3_500, 100_000, 3, Code::KeyCap), (900_000, 5_500, 5, Code::BalanceExhausted)] {
        let db = Db::empty();
        let user = db
            .write(move |tx| {
                shop(tx)?;
                let user = customer(tx, "crowd")?;
                add_credit(tx, user, RP(balance))?;
                key(tx, user, RP(cap), CapPeriod::Total)
            })
            .await;
        let tasks: Vec<_> = (0..64)
            .map(|_| {
                let store = db.store.clone();
                let reserve = ledger::Reserve { key: user, id: Id::random(), ..want(output(1_000)) };
                tokio::spawn(async move {
                    let slot = store.slot().unwrap();
                    match store.reserve(slot, reserve).await.unwrap() {
                        Admitted::Running(running) => Ok(running),
                        Admitted::Refused(refusal) => Err(refusal.code()),
                    }
                })
            })
            .collect();
        let (mut running, mut refused) = (Vec::new(), Vec::new());
        for task in tasks {
            match task.await.unwrap() {
                Ok(admitted) => running.push(admitted),
                Err(code) => refused.push(code),
            }
        }
        assert_eq!((running.len(), refused.len()), (fit, 64 - fit));
        assert!(refused.iter().all(|c| *c == Code::CreditReserved), "alone each of them would fit");
        db.is_sound().await;
        for request in running {
            let settle = used(request.request, 1_000);
            request.settle(settle).await.unwrap();
        }
        let alone =
            db.write(move |tx| ledger::reserve(tx, &ledger::Reserve { key: user, ..want(output(1_000)) })).await;
        assert!(matches!(alone, Admission::Refused(r) if r.code() == code), "Rp 500 are left");
        db.is_sound().await;
    }
}

#[tokio::test]
async fn money_3_3_an_absorbed_cost_never_makes_a_total_that_the_database_cannot_hold() {
    let db = Db::shop().await;
    db.sql("UPDATE models SET context_tokens = 9000000000 WHERE id = 1").await;
    let held = db.hold(output(1)).await;
    let usage = Usage { input: 9_000_000_000, ..Usage::default() };
    let settled = db.settle(Settle { usage, ..Settle::new(held.request, Ending::Ok) }).await;
    assert_eq!((settled.cost, settled.absorbed), (RP(1), Micros::ZERO), "above {MAX_AMOUNT:?} nothing is believed");
    assert_eq!(ModelId(1), MODEL);
    db.is_sound().await;
}

/// Reservations whose callers go away at any moment leave no hold behind.
#[tokio::test(flavor = "multi_thread")]
async fn money_3_3_thousands_of_callers_that_go_away_at_any_moment_leave_no_hold_behind() {
    let db = Db::shop().await;
    let tasks: Vec<_> = (0..2_000u64)
        .map(|n| {
            let store = db.store.clone();
            tokio::spawn(async move {
                let slot = store.slot().unwrap();
                let wait = Duration::from_micros(n * 7_919 % 20_000);
                let _ = tokio::time::timeout(wait, store.reserve(slot, want(output(10)))).await;
            })
        })
        .collect();
    for task in tasks {
        task.await.unwrap();
    }
    eventually("no hold is left", async || {
        db.store.unsettled() == 0 && db.one::<i64>("SELECT count(*) FROM holds").await == 0
    })
    .await;
    assert_eq!(db.wallet().await.balance, RP(100_000));
    db.is_sound().await;
}

/// 3.3: the input was larger than reserved, we cancelled: cost 0, whatever the reported number is.
#[tokio::test]
async fn money_3_3_a_call_that_we_cancelled_is_free_with_absurd_numbers_too() {
    let db = Db::shop().await;
    db.sql("UPDATE models SET context_tokens = 9000000000000").await;
    let hold = db.hold(whole(20_000)).await;
    let settled = db
        .settle(Settle {
            bill: Bill::Us,
            ending: Ending::Stopped,
            usage: Usage { input: 2_000_000_000, ..Usage::default() },
            ..used(hold.request, 0)
        })
        .await;
    assert_eq!((settled.cost, settled.absorbed), (Micros::ZERO, blance_money::MAX_AMOUNT));
    assert_eq!(alerts(&db).await, 1);
    db.is_sound().await;
}

/// 3.3: "Settle never fails because of numbers."
#[tokio::test]
async fn money_3_3_token_totals_of_an_hour_never_stop_a_settlement() {
    let db = Db::shop().await;
    db.sql("UPDATE models SET context_tokens = 9223372036854775807").await;
    for _ in 0..3 {
        let hold = db.hold(whole(10)).await;
        let settle = Settle { usage: Usage { input: u64::MAX, ..Usage::default() }, ..used(hold.request, 0) };
        db.store.write(move |tx| ledger::settle(tx, &settle)).await.unwrap();
    }
    db.is_sound().await;
}

/// Every state of key and account between reserve and settle, and every way out: all sums must hold.
#[tokio::test]
async fn money_3_3_whatever_happens_between_reserve_and_settle_the_sums_hold() {
    let changes = [
        "UPDATE api_keys SET state = 'paused'",
        "UPDATE api_keys SET state = 'blocked'",
        "UPDATE api_keys SET state = 'deleted', secret_enc = NULL, lookup_hash = NULL",
        "UPDATE api_keys SET expires_at = 1",
        "UPDATE users SET state = 'frozen'",
        "UPDATE users SET state = 'closing'",
        "UPDATE users SET state = 'erased', email_enc = NULL, email_key = NULL, username = 'erased-' || id",
    ];
    for change in changes {
        for late in [false, true] {
            for (used_rp, period) in [(1u64, CapPeriod::Day), (10_000, CapPeriod::Total), (49_000, CapPeriod::Week)] {
                let db = Db::shop().await;
                let old = db.second();
                db.write(move |tx| ledger::set_cap(tx, KeyId(1), RP(50_000), period, tx.now())).await;
                let hold = old.hold(whole(10_000)).await;
                db.sql(change).await;
                if late {
                    let name = old.store.instance().to_owned();
                    db.write(move |tx| ledger::release_lost(tx, &name)).await;
                }
                let settled = old.spend(hold.request, used_rp).await;
                assert_eq!(settled.outcome, if late { Outcome::Late } else { Outcome::Closed });
                // Output above the limit is believed up to 1 024 more.
                assert_eq!(settled.cost + settled.absorbed, RP(i64::try_from(used_rp.min(11_024)).unwrap()));
                assert_eq!(old.spend(hold.request, used_rp).await.outcome, Outcome::Nothing);
                db.is_sound().await;
                assert!(matches!(db.reserve(whole(1)).await, Admission::Refused(Refusal::NotActive(_))), "{change}");
                if change.contains("erased") {
                    assert_eq!(db.one::<i64>("SELECT count(*) FROM outbox WHERE user_id IS NOT NULL").await, 0);
                }
            }
        }
    }
}

#[tokio::test]
async fn money_3_1_the_smallest_and_the_largest_numbers_hold() {
    let db = Db::shop().await;
    let (_, mut other) = db.store.listen(UserId(2)).await.unwrap();
    let max = MAX_AMOUNT;
    db.write(move |tx| {
        add_credit(tx, UserId(1), max - RP(100_000))?;
        ledger::set_cap(tx, KeyId(1), max, CapPeriod::Total, tx.now())
    })
    .await;
    assert!(db.store.write(|tx| add_credit(tx, UserId(1), Micros::new(1))).await.is_err());
    // Everything at once, then one micro more.
    let all = Ask { input: max, output_rate: 0, asked: 0, floor: 0 };
    let hold = db.hold(all).await;
    let one = Ask { input: Micros::new(1), ..all };
    assert!(matches!(db.refusal(one).await, Refusal::Short(s) if s.code == Code::CreditReserved));
    for amount in [Micros::new(i64::MAX), Micros::new(i64::MIN), Micros::new(-1), max] {
        db.write(move |tx| ledger::resize(tx, hold.request, amount)).await;
        db.is_sound().await;
    }
    db.spend(hold.request, u64::MAX).await;
    db.is_sound().await;
    for ask in [
        Ask { input: Micros::new(i64::MAX), output_rate: i64::MAX, asked: u64::MAX, floor: u64::MAX },
        Ask { input: Micros::ZERO, output_rate: i64::MAX, asked: 1, floor: 1 },
    ] {
        assert!(matches!(db.reserve(ask).await, Admission::Refused(_)));
    }
    // Down to the last micro of a cap.
    db.write(|tx| {
        let left = ledger::key_money(tx, KeyId(1), tx.now())?;
        ledger::set_cap(tx, KeyId(1), left.spent + Micros::new(1), CapPeriod::Total, tx.now())
    })
    .await;
    let last = db.hold(one).await;
    db.settle(Settle { usage: Usage { output: 9, ..Usage::default() }, ..used(last.request, 0) }).await;
    let key = db.key().await;
    assert!(key.spent <= key.cap);
    assert!(matches!(db.reserve(one).await, Admission::Refused(_)));
    db.is_sound().await;
    let heard = tokio::time::timeout(Duration::from_millis(1_300), other.next()).await;
    assert!(heard.is_err(), "another customer heard {heard:?}");
}
