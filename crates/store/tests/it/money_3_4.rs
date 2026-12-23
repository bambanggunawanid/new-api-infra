//! Key caps: periods, changes, states, notices.

use std::time::Duration;

use blance_common::{KeyId, Ms, OrderId, RequestId, UserId};
use blance_money::{Ask, MAX_AMOUNT, Micros};
use blance_shapes::{CapPeriod, Code, KeyState, Live, Notice};
use blance_store::ledger::{self, AddKey, Admission, Credit, CreditFrom, Debit, DebitFor, KeyMoney, Refusal, Reserve};
use blance_store::names::{Channel, StateBy};
use blance_store::outbox;
use blance_store::{StoreError, Tx};

use crate::common::*;

/// A shop whose key has this cap and period from the start.
async fn with_cap(cap: i64, period: CapPeriod) -> Db {
    let db = Db::empty();
    db.write(move |tx| {
        shop(tx)?;
        // The key that the tests use; the one of the shop goes away.
        tx.execute("DELETE FROM api_keys", ())?;
        key(tx, UserId(1), RP(cap), period)?;
        Ok(())
    })
    .await;
    db
}

async fn set_cap(db: &Db, cap: i64, period: CapPeriod) -> KeyMoney {
    db.write(move |tx| ledger::set_cap(tx, KeyId(1), RP(cap), period, tx.now())).await
}

async fn stopped_at(db: &Db) -> Option<Ms> {
    db.one("SELECT stopped_at FROM api_keys WHERE id = 1").await
}

/// Every notice for the customer, in the order it was written.
async fn notices(db: &Db) -> Vec<Notice> {
    db.write(|tx| outbox::take(tx, Channel::Email, 100)).await.into_iter().map(|m| m.notice).collect()
}

#[tokio::test]
async fn money_3_4_every_key_has_a_cap_above_zero() {
    let db = Db::shop().await;
    for cap in [Micros::ZERO, RP(-5), MAX_AMOUNT + Micros::new(1)] {
        let made = db.store.write(move |tx| key(tx, UserId(1), cap, CapPeriod::Total)).await;
        assert!(matches!(made, Err(StoreError::Refused(_))), "{made:?}");
        let set = db.store.write(move |tx| ledger::set_cap(tx, KeyId(1), cap, CapPeriod::Day, tx.now())).await;
        assert!(matches!(set, Err(StoreError::Refused(_))), "{set:?}");
    }
    let direct = db.store.write(|tx| Ok::<_, StoreError>(tx.execute("UPDATE api_keys SET cap = 0", ())?)).await;
    assert!(direct.unwrap_err().constraint().is_some(), "the table refuses it too");
    assert_eq!(db.key().await.cap, RP(50_000));
}

#[tokio::test]
async fn money_3_4_a_new_period_begins_with_the_first_request_in_it() {
    for (period, last_moment) in [
        (CapPeriod::Day, "2026-12-23T16:59:59.999Z"),
        (CapPeriod::Week, "2026-12-27T16:59:59.999Z"),
        (CapPeriod::Month, "2026-12-31T16:59:59.999Z"),
    ] {
        let db = with_cap(1_000, period).await;
        db.request(1_000).await;
        db.clock.set(at(last_moment));
        assert_eq!(db.refusal(output(1)).await.code(), Code::KeyCap, "{period:?}");
        assert!(stopped_at(&db).await.is_some());
        db.clock.advance(Duration::from_millis(1));
        // Whoever reads sees the new period at once, although no request has begun it.
        let key = db.key().await;
        assert_eq!((key.spent, key.left, key.state), (Micros::ZERO, RP(1_000), KeyState::Working));
        assert_eq!(key.period_start, db.store.now());
        assert_eq!(
            db.one::<Micros>("SELECT spent FROM api_keys").await,
            RP(1_000),
            "the row is not written by reading"
        );
        db.request(400).await;
        let key = db.key().await;
        assert_eq!((key.spent, key.spent_ever, key.period_start), (RP(400), RP(1_400), db.store.now()));
        assert_eq!(stopped_at(&db).await, None);
        db.is_sound().await;
    }
}

#[tokio::test]
async fn money_3_4_total_never_begins_again() {
    let db = with_cap(1_000, CapPeriod::Total).await;
    db.request(1_000).await;
    db.clock.advance(DAY * 400);
    let key = db.key().await;
    assert_eq!((key.spent, key.period_end, key.state), (RP(1_000), None, KeyState::AtCap));
    assert_eq!(db.refusal(output(1)).await.code(), Code::KeyCap);
}

#[tokio::test]
async fn money_3_4_a_refused_request_also_begins_the_new_period() {
    let db = with_cap(1_000, CapPeriod::Day).await;
    db.request(900).await;
    db.clock.advance(DAY);
    assert_eq!(db.refusal(output(2_000)).await.code(), Code::KeyCap);
    let (spent, start): (Micros, Ms) = db
        .read(|c| Ok(c.query_row("SELECT spent, period_start FROM api_keys", (), |r| Ok((r.get(0)?, r.get(1)?)))?))
        .await;
    assert_eq!((spent, start), (Micros::ZERO, at("2026-12-23T17:00:00Z")));
    assert_eq!((stopped_at(&db).await, db.key().await.state), (None, KeyState::Working), "all of the new cap is left");
    db.is_sound().await;
}

/// 23:59 reserved, 00:05 settled: the same result whether somebody else called in between or not.
#[tokio::test]
async fn money_3_4_a_request_belongs_to_the_period_in_which_it_was_reserved() {
    for another_in_between in [false, true] {
        let db = with_cap(10_000, CapPeriod::Day).await;
        db.clock.set(at("2026-12-23T16:59:00Z"));
        let night = db.hold(output(8_000)).await;
        if another_in_between {
            db.clock.set(at("2026-12-23T17:01:00Z"));
            db.request(1).await;
        }
        db.clock.set(at("2026-12-23T17:05:00Z"));
        db.spend(night.request, 8_000).await;
        db.clock.advance(MINUTE);
        db.request(1).await;
        let key = db.key().await;
        let others = if another_in_between { 2 } else { 1 };
        assert_eq!((key.spent, key.spent_ever), (RP(others), RP(8_000 + others)));
        db.is_sound().await;
    }
}

#[tokio::test]
async fn money_3_4_a_hold_of_an_earlier_period_is_never_raised() {
    let db = with_cap(10_000, CapPeriod::Day).await;
    db.clock.set(at("2026-12-23T16:59:00Z"));
    let night = db.hold(output(1_000)).await;
    db.clock.set(at("2026-12-23T17:01:00Z"));
    db.request(1).await;
    let raise = db.write(move |tx| ledger::resize(tx, night.request, RP(5_000))).await;
    assert_eq!(raise, ledger::Resized::NoRoom { hold: RP(1_000), room: Micros::ZERO });
    let settled = db.spend(night.request, 1_500).await;
    assert_eq!((settled.cost, settled.absorbed), (RP(1_000), RP(500)));
    // Until somebody begins the new day, the old one still has room.
    let db = with_cap(10_000, CapPeriod::Day).await;
    db.clock.set(at("2026-12-23T16:59:00Z"));
    let night = db.hold(output(1_000)).await;
    db.clock.set(at("2026-12-23T17:01:00Z"));
    assert_eq!(db.spend(night.request, 1_500).await.cost, RP(1_500));
    db.is_sound().await;
}

#[tokio::test]
async fn money_3_4_a_clock_that_goes_back_over_midnight_does_not_hand_out_the_day_twice() {
    let db = with_cap(1_000, CapPeriod::Day).await;
    db.clock.set(at("2026-12-23T17:00:10Z"));
    db.request(700).await;
    db.clock.set(at("2026-12-23T16:59:50Z"));
    assert_eq!(db.key().await.left, RP(300), "it is still the day that has begun");
    let held = db.hold(output(300)).await;
    assert_eq!(held.started_at, at("2026-12-23T17:00:10Z"), "for this key time does not run backwards");
    db.spend(held.request, 300).await;
    assert_eq!(db.refusal(output(1)).await.code(), Code::KeyCap);
    db.is_sound().await;
    // Also when the period is changed forth and back in these seconds.
    set_cap(&db, 1_000, CapPeriod::Week).await;
    set_cap(&db, 1_000, CapPeriod::Day).await;
    db.clock.set(at("2026-12-23T17:00:20Z"));
    assert_eq!(db.refusal(output(1)).await.code(), Code::KeyCap);
    assert_eq!(db.key().await.spent, RP(1_000));
    db.is_sound().await;
}

#[tokio::test]
async fn money_3_4_changing_the_period_counts_what_was_spent_since_it_began() {
    let db = with_cap(50_000, CapPeriod::Total).await;
    db.clock.set(at("2026-12-24T03:00:00Z"));
    db.request(1).await; // this month and this week
    db.clock.set(at("2026-12-30T03:00:00Z"));
    db.request(10).await; // this week and month
    db.clock.set(at("2026-12-31T03:00:00Z"));
    db.request(100).await; // today, 10:00 in Jakarta
    let made = at("2026-12-23T07:00:00Z");
    for (period, spent, start) in [
        (CapPeriod::Day, 100, at("2026-12-30T17:00:00Z")),
        (CapPeriod::Week, 110, at("2026-12-27T17:00:00Z")),
        // Not before the key was made.
        (CapPeriod::Month, 111, made),
        (CapPeriod::Total, 111, made),
    ] {
        let key = set_cap(&db, 40_000, period).await;
        assert_eq!((key.period, key.spent, key.period_start, key.cap), (period, RP(spent), start, RP(40_000)));
        assert_eq!(key.spent_ever, RP(111));
        db.is_sound().await;
    }
}

#[tokio::test]
async fn money_3_4_changing_only_the_cap_begins_a_period_that_is_due() {
    let db = with_cap(1_000, CapPeriod::Day).await;
    db.request(900).await;
    assert_eq!(set_cap(&db, 2_000, CapPeriod::Day).await.spent, RP(900));
    db.clock.advance(DAY);
    let key = set_cap(&db, 3_000, CapPeriod::Day).await;
    assert_eq!((key.spent, key.period_start), (Micros::ZERO, at("2026-12-23T17:00:00Z")));
    db.is_sound().await;
}

#[tokio::test]
async fn money_3_4_an_imported_key_keeps_what_it_spent_before() {
    let db = Db::shop().await;
    let old = db
        .write(|tx| {
            ledger::add_key(tx, &ledger::AddKey { spent: RP(700), ..new_key(UserId(1), RP(1_000), CapPeriod::Total) })
        })
        .await;
    let money = async |db: &Db| db.read(move |c| ledger::key_money(c, old, c.now())).await;
    let key = money(&db).await;
    assert_eq!((key.spent, key.spent_ever, key.left), (RP(700), RP(700), RP(300)));
    let key = db.write(move |tx| ledger::set_cap(tx, old, RP(1_000), CapPeriod::Month, tx.now())).await;
    assert_eq!((key.spent, key.spent_ever), (Micros::ZERO, RP(700)), "nothing of it was a request here");
    db.is_sound().await;
}

#[tokio::test]
async fn money_3_4_a_cap_may_be_set_below_what_was_spent() {
    let db = with_cap(50_000, CapPeriod::Total).await;
    db.request(30_000).await;
    let running = db.hold(output(8_000)).await;
    let key = set_cap(&db, 20_000, CapPeriod::Total).await;
    assert_eq!((key.state, key.left, key.held), (KeyState::AtCap, Micros::ZERO, RP(8_000)));
    assert_eq!(db.refusal(output(1)).await.code(), Code::KeyCap);
    // Between spent and spent + held.
    set_cap(&db, 35_000, CapPeriod::Total).await;
    db.spend(running.request, 6_000).await;
    db.is_sound().await;
    set_cap(&db, 40_000, CapPeriod::Total).await;
    db.hold(output(4_000)).await;
}

#[tokio::test]
async fn money_3_4_the_table_itself_lets_a_key_shrink_but_never_grow_past_its_cap() {
    let db = with_cap(100, CapPeriod::Total).await;
    db.sql("UPDATE api_keys SET spent = 60, spent_ever = 60, held = 30, cap = 100").await;
    let refused = async |sql: &'static str| {
        let result = db.store.write(move |tx| Ok::<_, StoreError>(tx.execute(sql, ())?)).await;
        result.unwrap_err().constraint().map(str::to_owned)
    };
    db.sql("UPDATE api_keys SET cap = 20").await;
    assert_eq!(refused("UPDATE api_keys SET held = held + 1").await.unwrap(), "a key may not grow past its cap");
    assert!(refused("UPDATE api_keys SET spent = spent + 31, held = held - 30").await.is_some());
    db.sql("UPDATE api_keys SET spent = spent + 25, held = held - 30").await;
    db.sql("UPDATE api_keys SET cap = 200").await;
    db.sql("UPDATE api_keys SET held = held + 115").await;
    assert!(refused("UPDATE api_keys SET held = held + 1").await.is_some());
}

#[tokio::test]
async fn money_3_4_changes_take_effect_with_the_next_request() {
    let db = with_cap(1_000, CapPeriod::Total).await;
    db.request(1_000).await;
    assert_eq!(db.refusal(output(500)).await.code(), Code::KeyCap);
    set_cap(&db, 2_000, CapPeriod::Total).await;
    db.request(500).await;
    db.sql("UPDATE api_keys SET state = 'paused'").await;
    assert_eq!(db.refusal(output(500)).await.code(), Code::KeyPaused);
    db.sql("UPDATE api_keys SET state = 'active'").await;
    let running = db.hold(output(100)).await;
    let closed = db.write(|tx| ledger::close_key(tx, KeyId(1), StateBy::Customer, None)).await;
    assert!(closed);
    assert_eq!(db.refusal(output(1)).await.code(), Code::InvalidApiKey);
    // What ran when the key was deleted is still charged to it.
    assert_eq!(db.spend(running.request, 80).await.cost, RP(80));
    let key = db.key().await;
    assert_eq!((key.deleted, key.spent, key.held), (true, RP(1_580), Micros::ZERO));
    assert!(!db.write(|tx| ledger::close_key(tx, KeyId(1), StateBy::Customer, None)).await, "only once");
    db.is_sound().await;
}

#[tokio::test]
async fn money_3_4_states_in_their_order() {
    let db = with_cap(1_000, CapPeriod::Total).await;
    let state = async || db.key().await.state;
    assert_eq!(state().await, KeyState::Unused);
    db.request(799).await;
    assert_eq!(state().await, KeyState::Working);
    db.request(1).await;
    assert_eq!(state().await, KeyState::NearCap, "80 %");
    db.request(199).await;
    assert_eq!(state().await, KeyState::NearCap, "exactly Rp 1 is left");
    db.request(1).await;
    assert_eq!(state().await, KeyState::AtCap);
    db.sql("UPDATE api_keys SET expires_at = 1798009200000").await;
    assert_eq!(state().await, KeyState::Expired);
    db.sql("UPDATE api_keys SET state = 'paused'").await;
    assert_eq!(state().await, KeyState::Paused);
    db.sql("UPDATE api_keys SET state = 'blocked'").await;
    assert_eq!(state().await, KeyState::Blocked);
}

#[tokio::test]
async fn money_3_4_a_key_is_stopped_from_a_refusal_for_its_cap_until_the_next_accepted_request() {
    let db = with_cap(10_000, CapPeriod::Total).await;
    let large = Ask { input: RP(9_990), ..output(1) };
    db.request(2_000).await;
    // Simply too large for it: the key can do everything else. So it is until 80 % are spent or held.
    let held = db.hold(whole(5_999)).await;
    assert_eq!(db.refusal(large).await.code(), Code::KeyCap);
    assert_eq!((stopped_at(&db).await, db.key().await.state), (None, KeyState::Working));
    db.spend(held.request, 0).await;
    let held = db.hold(whole(6_000)).await;
    assert_eq!(db.refusal(large).await.code(), Code::KeyCap);
    db.spend(held.request, 0).await;
    assert_eq!(db.key().await.state, KeyState::AtCap, "although Rp 8.000 are left");
    let first = stopped_at(&db).await.unwrap();
    db.clock.advance(MINUTE);
    db.refusal(large).await;
    assert_eq!(stopped_at(&db).await, Some(first), "written only when it changes");
    db.request(10).await;
    assert_eq!((stopped_at(&db).await, db.key().await.state), (None, KeyState::Working));
    // A change of the cap or of the period clears it as well.
    for period in [CapPeriod::Total, CapPeriod::Month] {
        let held = db.hold(whole(6_500)).await;
        db.refusal(large).await;
        db.spend(held.request, 0).await;
        assert!(stopped_at(&db).await.is_some());
        set_cap(&db, 10_000, period).await;
        assert_eq!(stopped_at(&db).await, None);
    }
}

#[tokio::test]
async fn money_3_4_a_refusal_for_other_reasons_does_not_stop_the_key() {
    let db = with_cap(200_000, CapPeriod::Total).await;
    assert_eq!(db.refusal(Ask { input: RP(150_000), ..output(1) }).await.code(), Code::BalanceExhausted);
    db.hold(whole(99_000)).await;
    assert_eq!(db.refusal(output(4_096)).await.code(), Code::CreditReserved);
    assert_eq!(stopped_at(&db).await, None);
}

#[tokio::test]
async fn money_3_4_near_and_at_its_cap_are_told_once_in_a_period_and_for_a_cap() {
    let db = with_cap(1_000, CapPeriod::Day).await;
    db.request(500).await;
    assert!(notices(&db).await.is_empty());
    db.request(300).await;
    db.request(50).await;
    let told = notices(&db).await;
    let [Notice::KeyNearCap { spent_idr_micro, cap_idr_micro, cap_period, key_name, .. }] = &told[..] else {
        panic!("{told:?}")
    };
    assert_eq!((*spent_idr_micro, *cap_idr_micro, *cap_period), (RP(800), RP(1_000), CapPeriod::Day));
    assert_eq!(key_name, "my-app");
    db.request(150).await;
    assert!(matches!(&notices(&db).await[..], [Notice::KeyAtCap { .. }]));
    db.refusal(output(1)).await;
    assert!(notices(&db).await.is_empty(), "the refusal says nothing new");

    // Another cap, another notice. Straight to the end: only the last word.
    set_cap(&db, 2_000, CapPeriod::Day).await;
    db.request(1_000).await;
    assert!(matches!(&notices(&db).await[..], [Notice::KeyAtCap { cap_idr_micro, .. }] if *cap_idr_micro == RP(2_000)));

    // The next day.
    db.clock.advance(DAY);
    db.request(1_600).await;
    assert!(matches!(&notices(&db).await[..], [Notice::KeyNearCap { .. }]));
}

#[tokio::test]
async fn money_3_4_after_midnight_the_receipt_shows_the_new_day_and_nobody_is_warned_about_the_old_one() {
    let db = Db::shop().await;
    db.write(|tx| ledger::set_cap(tx, KeyId(1), RP(1_000), CapPeriod::Day, tx.now())).await;
    // Ten to midnight in Jakarta.
    db.clock.set(at("2026-12-23T16:50:00Z"));
    let held = db.hold(output(950)).await;
    db.clock.advance(MINUTE * 20);
    let settled = db.spend(held.request, 950).await;
    assert_eq!((settled.cost, settled.key_left), (RP(950), RP(1_000)));
    let key = db.key().await;
    assert_eq!((key.spent, key.left, key.state), (Micros::ZERO, RP(1_000), KeyState::Working));
    let told: i64 = db.one("SELECT count(*) FROM outbox WHERE kind IN ('key_near_cap', 'key_at_cap')").await;
    assert_eq!(told, 0);
    // The same numbers in the middle of a day.
    let held = db.hold(output(950)).await;
    assert_eq!(db.spend(held.request, 950).await.key_left, RP(50));
    assert_eq!(db.one::<i64>("SELECT count(*) FROM outbox WHERE kind = 'key_near_cap'").await, 1);
    db.is_sound().await;
}

#[tokio::test]
async fn money_3_4_a_refusal_for_the_cap_tells_the_customer_in_the_same_transaction() {
    let db = with_cap(1_000, CapPeriod::Total).await;
    db.request(700).await;
    db.hold(whole(100)).await;
    let refused = db
        .store
        .write(|tx| {
            assert!(matches!(ledger::reserve(tx, &want(output(5_000)))?, Admission::Refused(_)));
            Err::<(), _>(StoreError::Refused("something after it"))
        })
        .await;
    assert!(refused.is_err());
    assert!(notices(&db).await.is_empty() && stopped_at(&db).await.is_none(), "all or nothing");
    db.refusal(output(5_000)).await;
    assert!(matches!(&notices(&db).await[..], [Notice::KeyAtCap { .. }]));
}

#[tokio::test]
async fn money_3_4_the_dedupe_key_has_the_form_of_the_contract() {
    let db = with_cap(1_000, CapPeriod::Day).await;
    db.request(800).await;
    let key = db.one::<String>("SELECT public_id FROM api_keys").await;
    let dedupe = db.one::<String>("SELECT dedupe_key FROM outbox").await;
    // cap80:<key>:<period_start>:<cap>, and the way it goes out.
    assert_eq!(dedupe, format!("cap80:{key}:1798009200000:1000000000|mail"));
}

#[tokio::test]
async fn money_3_4_the_gift_pays_only_for_models_that_take_it() {
    let db = Db::shop().await;
    db.write(|tx| {
        let user = customer(tx, "newcomer")?;
        key(tx, user, RP(50_000), CapPeriod::Total)?;
        Ok(())
    })
    .await;
    let ask = |model| Reserve { key: KeyId(2), ..want_model(model, output(10)) };
    let refusal = async |model| match db.write(move |tx| ledger::reserve(tx, &ask(model))).await {
        Admission::Refused(refusal) => Some(refusal),
        Admission::Reserved(_) => None,
    };
    assert_eq!(refusal(MODEL).await.unwrap().code(), Code::BalanceExhausted, "there is no gift yet");
    db.write(|tx| {
        let from = ledger::CreditFrom::Welcome;
        let gift = ledger::Credit { user: UserId(3), from, amount: RP(5_000), actor: "system".to_owned() };
        ledger::credit(tx, &gift).map_err(|e| StoreError::Unreadable(e.to_string()))
    })
    .await;
    assert_eq!(refusal(MODEL).await, Some(Refusal::GiftOnly));
    assert_eq!(Refusal::GiftOnly.code(), Code::ModelNotAllowed);
    assert_eq!(refusal(FLAT).await, None);
    db.write(|tx| add_credit(tx, UserId(3), RP(1_000))).await;
    assert_eq!(refusal(MODEL).await, None, "other credit opens every model");
}

#[tokio::test]
async fn money_3_4_live_views_hear_when_the_state_of_a_key_changes() {
    let db = with_cap(1_000, CapPeriod::Total).await;
    db.request(700).await;
    let (_, mut live) = db.store.listen(UserId(1)).await.unwrap();
    let mut states = async |n: usize| {
        let mut states = Vec::new();
        while states.len() < n {
            if let Live::KeyState { key } = &*live.next().await.unwrap() {
                states.push(key.state);
            }
        }
        states
    };
    db.request(100).await;
    db.request(200).await;
    db.refusal(output(1)).await;
    set_cap(&db, 5_000, CapPeriod::Total).await;
    assert_eq!(states(4).await, [KeyState::NearCap, KeyState::AtCap, KeyState::AtCap, KeyState::Working]);
}

/// Nobody knows on which day it spent that, so a day, week or month could not count it (INV-7).
#[tokio::test]
async fn money_3_4_an_imported_key_has_the_period_total() {
    let db = Db::shop().await;
    for period in [CapPeriod::Day, CapPeriod::Week, CapPeriod::Month] {
        let key = AddKey { spent: RP(700), ..new_key(UserId(1), RP(1_000), period) };
        assert!(matches!(db.store.write(move |tx| ledger::add_key(tx, &key)).await, Err(StoreError::Refused(_))));
    }
    db.is_sound().await;
}

/// 3.4: a deleted key is gone; the end of its last request must not bring it back or send mails about it.
#[tokio::test]
async fn money_3_4_a_deleted_key_stays_gone_when_its_last_request_ends() {
    let db = Db::shop().await;
    let hold = db.hold(whole(45_000)).await;
    let (_, mut events) = db.store.listen(UserId(1)).await.unwrap();
    db.write(|tx| ledger::close_key(tx, KeyId(1), StateBy::Customer, None)).await;
    db.spend(hold.request, 45_000).await;
    let mut seen = Vec::new();
    while let Ok(Some(event)) = tokio::time::timeout(Duration::from_millis(1_500), events.next()).await {
        seen.push(match &*event {
            Live::KeyState { key } => format!("key_state {:?}", key.state),
            Live::KeyDeleted { .. } => "key_deleted".to_owned(),
            Live::Settled { .. } => "settled".to_owned(),
            Live::Balance { .. } => "balance".to_owned(),
            _ => "other".to_owned(),
        });
    }
    assert_eq!(seen, ["key_deleted", "settled", "balance"]);
    assert!(notices(&db).await.is_empty());
    db.is_sound().await;
}

/// A key that was once refused for a request that was too large is told as "at its cap"; the real end of the cap then?
#[tokio::test]
async fn money_3_4_the_real_end_of_a_cap_is_told_after_an_early_refusal() {
    let db = Db::shop().await;
    db.refusal(whole(60_000)).await;
    assert!(notices(&db).await.is_empty() && stopped_at(&db).await.is_none(), "the key can do everything else");
    db.request(50_000).await;
    assert!(matches!(&notices(&db).await[..], [Notice::KeyAtCap { .. }]));
}

async fn gift(db: &Db, amount: Micros) -> KeyId {
    db.write(move |tx| {
        ledger::credit(tx, &Credit { user: UserId(2), from: CreditFrom::Welcome, amount, actor: "system".into() })
            .unwrap();
        key(tx, UserId(2), RP(50_000), CapPeriod::Total)
    })
    .await
}

fn order(tx: &Tx, id: OrderId, rupiah: i64) {
    tx.execute(
        "INSERT INTO orders (id, user_id, method, provider, provider_mode, rupiah, state, created_at, updated_at,
                             expires_at, credited) VALUES (?1, 2, 'bank', 'tripay', 'sandbox', ?2, 'credited', 0, 0, 0, ?3)",
        (id, rupiah, rupiah * 1_000_000),
    )
    .unwrap();
}

/// 3.4: "An account whose only credit is the welcome gift may use only models with the feature gift".
#[tokio::test]
async fn money_3_4_a_payment_that_was_taken_back_does_not_open_every_model_for_the_gift() {
    let db = Db::shop().await;
    let key = gift(&db, RP(10_000)).await;
    let id: OrderId = "TU-20261223-ABCDEF".parse().unwrap();
    db.write(move |tx| {
        order(tx, id, 5_000);
        let from = CreditFrom::Topup(id);
        ledger::credit(tx, &Credit { user: UserId(2), from, amount: RP(5_000), actor: "payment:tripay".into() })
            .unwrap();
        let why = DebitFor::Reversal(id);
        ledger::debit(tx, &Debit { user: UserId(2), why, amount: RP(5_000), actor: "operator:rina".into() }).unwrap();
        tx.execute("UPDATE orders SET state = 'reversed', taken_back = credited", ())?;
        Ok(())
    })
    .await;
    db.is_sound().await;
    let answer = db.write(move |tx| ledger::reserve(tx, &Reserve { key, ..want(whole(10_000)) })).await;
    assert!(matches!(answer, Admission::Refused(Refusal::GiftOnly)), "the whole gift goes to a model it must not pay");
}

#[tokio::test]
async fn money_3_4_the_last_rupiah_of_the_gift_is_still_a_gift() {
    let db = Db::shop().await;
    let key = gift(&db, Micros::new(999_999)).await;
    let ask = Ask { input: Micros::ZERO, output_rate: 1_000, asked: 900, floor: 900 };
    let answer = db.write(move |tx| ledger::reserve(tx, &Reserve { key, ..want(ask) })).await;
    assert!(matches!(answer, Admission::Refused(Refusal::GiftOnly)), "{answer:?}");
}

/// Random periods, caps, raises and midnights; what a key spent since its period began can never pass its cap.
#[tokio::test]
async fn money_3_4_no_order_of_calls_passes_a_cap_that_stays_the_same() {
    let mut seed = 0x9E37_79B9_7F4A_7C15u64;
    let mut next = move |n: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed % n
    };
    for _ in 0..12 {
        let db = Db::shop().await;
        let mut open: Vec<RequestId> = Vec::new();
        for _ in 0..150 {
            match next(9) {
                0..=2 => {
                    if let Admission::Reserved(r) = db.reserve(output(next(20_000) + 1)).await {
                        open.push(r.request);
                    }
                }
                3 | 4 if !open.is_empty() => {
                    let i = usize::try_from(next(open.len() as u64)).unwrap();
                    db.spend(open.swap_remove(i), next(40_000)).await;
                }
                5 if !open.is_empty() => {
                    let i = usize::try_from(next(open.len() as u64)).unwrap();
                    let (id, to) = (open[i], RP(i64::try_from(next(30_000)).unwrap()));
                    db.write(move |tx| ledger::resize(tx, id, to)).await;
                }
                6 => {
                    let period = [CapPeriod::Total, CapPeriod::Day, CapPeriod::Week, CapPeriod::Month]
                        [usize::try_from(next(4)).unwrap()];
                    db.write(move |tx| ledger::set_cap(tx, KeyId(1), RP(50_000), period, tx.now())).await;
                }
                7 => db.clock.advance(Duration::from_secs(next(40) * 60)),
                _ => {
                    if next(4) == 0 {
                        db.write(|tx| add_credit(tx, UserId(1), RP(10_000))).await;
                    }
                }
            }
            let broken: i64 = db
                .one(
                    "SELECT count(*) FROM api_keys k WHERE k.spent > k.cap OR k.spent <> CASE WHEN k.cap_period = 'total'
                     THEN k.spent_ever ELSE (SELECT coalesce(sum(cost), 0) FROM requests
                     WHERE key_id = k.id AND started_at >= k.period_start) END",
                )
                .await;
            assert_eq!(broken, 0);
        }
        db.is_sound().await;
    }
}
