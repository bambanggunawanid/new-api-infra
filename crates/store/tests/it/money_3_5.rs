//! The ledger: every source once, hourly totals, old rows, and the invariants themselves.

use std::time::Duration;

use blance_common::{Id, KeyId, Ms, OrderId, ProviderId, UserId, Usr, random_base62};
use blance_money::{MAX_AMOUNT, Micros};
use blance_shapes::{CapPeriod, Live, Notice};
use blance_store::ledger::{self, Credit, CreditFrom, Debit, DebitFor, Ending, LedgerError, Posted, Settle};
use blance_store::names::Channel;
use blance_store::{StoreError, Tx, outbox, purge};

use crate::common::*;

const USER: UserId = UserId(1);

fn credit(from: CreditFrom, rupiah: i64) -> Credit {
    Credit { user: USER, from, amount: RP(rupiah), actor: "payment:tripay".to_owned() }
}

fn debit(why: DebitFor, rupiah: i64) -> Debit {
    Debit { user: USER, why, amount: RP(rupiah), actor: "operator:rina".to_owned() }
}

async fn post(db: &Db, credit: Credit) -> Result<Posted, LedgerError> {
    db.store.write(move |tx| ledger::credit(tx, &credit)).await
}

async fn take(db: &Db, debit: Debit) -> Result<Posted, LedgerError> {
    db.store.write(move |tx| ledger::debit(tx, &debit)).await
}

fn order(tx: &Tx, rupiah: i64) -> Result<OrderId, StoreError> {
    let id = OrderId::new(tx.now());
    tx.execute(
        "INSERT INTO orders (id, user_id, method, provider, provider_mode, rupiah, state, created_at, updated_at, expires_at)
         VALUES (?1, 1, 'bank', 'tripay', 'sandbox', ?2, 'pending', ?3, ?3, ?3)",
        (id, rupiah, tx.now()),
    )?;
    Ok(id)
}

async fn rules(db: &Db) -> Vec<&'static str> {
    db.read(ledger::check).await.into_iter().map(|v| v.rule).collect()
}

#[tokio::test]
async fn money_3_5_every_source_counts_once_with_its_own_reference() {
    let db = Db::shop().await;
    let public = db.one::<Id<Usr>>("SELECT public_id FROM users WHERE id = 1").await;
    let paid = db.write(|tx| order(tx, 20_000)).await;
    db.write(move |tx| {
        tx.execute("UPDATE orders SET state = 'credited', credited = ?2 WHERE id = ?1", (paid, RP(20_000)))?;
        Ok(())
    })
    .await;
    let mut hash = [0u8; 32];
    hash[0] = 0xab;
    let note = db.write(|tx| note(tx, USER)).await;
    for (from, kind, reference) in [
        (CreditFrom::Topup(paid), "topup", paid.to_string()),
        (CreditFrom::Code { hash }, "code", format!("code:ab{}", "0".repeat(30))),
        (CreditFrom::Welcome, "welcome", public.to_string()),
        (CreditFrom::Add { form: "a".repeat(22), note }, "add", format!("form:{}", "a".repeat(22))),
        (CreditFrom::Import { old_id: 41 }, "import", "old:41".to_owned()),
    ] {
        let before = db.wallet().await.balance;
        let first = post(&db, credit(from.clone(), 20_000)).await.unwrap();
        assert!(first.is_new && first.balance_after == before + RP(20_000));
        let again = post(&db, credit(from, 20_000)).await.unwrap();
        assert_eq!(again, Posted { is_new: false, ..first }, "the first result again");
        assert_eq!(db.wallet().await.balance, before + RP(20_000));
        let row: (String, String, Micros) = db
            .read(move |c| {
                let sql = "SELECT kind, ref, amount FROM ledger WHERE id = ?1";
                Ok(c.query_row(sql, [first.id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?)
            })
            .await;
        assert_eq!(row, (kind.to_owned(), reference, RP(20_000)));
    }
    db.is_sound().await;
}

#[tokio::test]
async fn money_3_5_the_same_source_for_somebody_else_or_another_amount_is_an_error_and_an_alert() {
    let db = Db::shop().await;
    let from = CreditFrom::Import { old_id: 7 };
    post(&db, credit(from.clone(), 500)).await.unwrap();
    let other_amount = post(&db, credit(from.clone(), 501)).await;
    assert!(matches!(other_amount, Err(LedgerError::Conflict)));
    let other_user = post(&db, Credit { user: UserId(2), ..credit(from, 500) }).await;
    assert!(matches!(other_user, Err(LedgerError::Conflict)));
    assert_eq!(db.wallet().await.balance, RP(100_500));
    // The closure failed and was taken back, but its alert was not. Both are about one source: one alert.
    let alerts = db.write(|tx| outbox::take(tx, Channel::TelegramOps, 9)).await;
    assert!(
        matches!(&alerts[..], [m] if matches!(&m.notice, Notice::Oddity { what } if what.contains("import old:7")))
    );
    db.is_sound().await;
}

#[tokio::test]
async fn money_3_5_nobody_posts_zero_or_less() {
    let db = Db::shop().await;
    for amount in [0, -5] {
        assert!(matches!(post(&db, credit(CreditFrom::Welcome, amount)).await, Err(LedgerError::NotPositive)));
        assert!(matches!(take(&db, debit(DebitFor::Closing { note: 1 }, amount)).await, Err(LedgerError::NotPositive)));
    }
}

#[tokio::test]
async fn money_3_5_a_balance_never_passes_the_largest_amount() {
    let db = Db::shop().await;
    let room = MAX_AMOUNT - RP(100_000);
    let too_much = Credit { amount: room + Micros::new(1), ..credit(CreditFrom::Import { old_id: 1 }, 1) };
    assert!(matches!(post(&db, too_much).await, Err(LedgerError::TooLarge)));
    let exactly = Credit { amount: room, ..credit(CreditFrom::Import { old_id: 1 }, 1) };
    assert_eq!(post(&db, exactly).await.unwrap().balance_after, MAX_AMOUNT);
    db.is_sound().await;
}

#[tokio::test]
async fn money_3_5_an_error_changes_nothing_so_the_closure_may_go_on() {
    let db = Db::shop().await;
    // What a payment does when the balance is full: the order is put aside in the same transaction.
    let state: String = db
        .write(|tx| {
            let order = order(tx, 1)?;
            let too_much = Credit { amount: MAX_AMOUNT, ..credit(CreditFrom::Topup(order), 1) };
            assert!(matches!(ledger::credit(tx, &too_much), Err(LedgerError::TooLarge)));
            tx.execute("UPDATE orders SET state = 'needs_review' WHERE id = ?1", [order])?;
            Ok(tx.query_row("SELECT state FROM orders", (), |r| r.get(0))?)
        })
        .await;
    assert_eq!(state, "needs_review");
    db.is_sound().await;
}

#[tokio::test]
async fn money_3_5_credit_is_never_taken_below_what_is_held() {
    let db = Db::shop().await;
    let held = db.hold(output(8_000)).await;
    let note = db.write(|tx| note(tx, USER)).await;
    let form = |n: u8| DebitFor::Take { form: format!("{n}"), note };
    match take(&db, debit(form(1), 92_001)).await {
        Err(LedgerError::NotFree { free }) => assert_eq!(free, RP(92_000)),
        other => panic!("{other:?}"),
    }
    assert_eq!(take(&db, debit(form(2), 92_000)).await.unwrap().balance_after, RP(8_000));
    assert_eq!(db.wallet().await.free, Micros::ZERO);
    db.spend(held.request, 8_000).await;
    assert_eq!(db.wallet().await.balance, Micros::ZERO);
    db.is_sound().await;
}

#[tokio::test]
async fn money_3_5_a_payment_can_be_taken_back_in_parts() {
    let db = Db::shop().await;
    let paid = db
        .write(|tx| {
            let id = order(tx, 50_000)?;
            tx.execute("UPDATE orders SET state = 'credited', credited = ?2 WHERE id = ?1", (id, RP(50_000)))?;
            Ok(id)
        })
        .await;
    post(&db, credit(CreditFrom::Topup(paid), 50_000)).await.unwrap();
    for part in 1..=3 {
        let posted = take(&db, debit(DebitFor::Reversal(paid), 10_000)).await.unwrap();
        assert!(posted.is_new, "every call is one more part, also with the same amount");
        db.write(move |tx| {
            tx.execute(
                "UPDATE orders SET state = 'reversed', taken_back = taken_back + ?2 WHERE id = ?1",
                (paid, RP(10_000)),
            )?;
            let reference: String =
                tx.query_row("SELECT ref FROM ledger ORDER BY id DESC LIMIT 1", (), |r| r.get(0))?;
            assert_eq!(reference, format!("{paid}/{part}"));
            Ok(())
        })
        .await;
    }
    assert_eq!(db.wallet().await.balance, RP(120_000));
    db.is_sound().await;
}

#[tokio::test]
async fn money_3_5_closing_an_account_takes_the_whole_balance_once() {
    let db = Db::shop().await;
    let public = db.one::<String>("SELECT public_id FROM users WHERE id = 1").await;
    let note = db.write(|tx| note(tx, USER)).await;
    let all = Debit { actor: "customer".to_owned(), ..debit(DebitFor::Closing { note }, 100_000) };
    assert!(take(&db, all.clone()).await.unwrap().is_new);
    assert!(!take(&db, all).await.unwrap().is_new);
    let row: (String, String, Micros) = db
        .read(|c| {
            let sql = "SELECT kind, ref, amount FROM ledger ORDER BY id DESC LIMIT 1";
            Ok(c.query_row(sql, (), |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?)
        })
        .await;
    assert_eq!(row, ("take".to_owned(), format!("close:{public}"), RP(-100_000)));
    db.is_sound().await;
}

/// PAR-286: the ledger is in rupiah and only grows.
#[tokio::test]
async fn money_3_5_the_ledger_and_the_prices_cannot_be_rewritten() {
    let db = Db::shop().await;
    for sql in [
        "UPDATE ledger SET amount = 7",
        "DELETE FROM ledger",
        "INSERT OR REPLACE INTO ledger (id, user_id, at, kind, amount, balance_after, ref, actor)
         VALUES (1, 1, 0, 'topup', 7, 7, 'TU-1', 'x')",
        "UPDATE prices SET input = 0",
        "DELETE FROM prices",
        "INSERT INTO ledger (user_id, at, kind, amount, balance_after, ref, actor) VALUES (1, 0, 'topup', -5, 1, 'a', 'x')",
        "INSERT INTO ledger (user_id, at, kind, amount, balance_after, ref, actor) VALUES (1, 0, 'add', 5, 1, 'a', 'x')",
    ] {
        let result = db.store.write(move |tx| Ok::<_, StoreError>(tx.execute(sql, ())?)).await;
        assert!(result.unwrap_err().constraint().is_some(), "{sql}");
    }
    db.is_sound().await;
}

#[tokio::test]
async fn money_3_5_a_request_counts_in_the_hour_it_started_with_its_last_provider() {
    let db = Db::shop().await;
    db.clock.set(at("2026-12-23T07:59:59Z"));
    let held = db.hold(output(500)).await;
    db.clock.set(at("2026-12-23T09:10:00Z"));
    db.settle(Settle { provider: Some(ProviderId(2)), ..used(held.request, 300) }).await;
    let hour: (Ms, i64, i64, Micros) = db
        .read(|c| {
            let sql = "SELECT hour, provider_id, requests, cost FROM usage_hours";
            Ok(c.query_row(sql, (), |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?)
        })
        .await;
    assert_eq!(hour, (at("2026-12-23T07:00:00Z"), 2, 1, RP(300)));
    assert_eq!(db.one::<i64>("SELECT provider_id FROM requests").await, 2);
    db.is_sound().await;
}

#[tokio::test]
async fn money_3_5_what_a_request_costs_us_comes_from_its_route_or_else_from_the_price() {
    let db = Db::shop().await;
    let ours = async |route: Option<i64>, provider: i64| {
        let held = db.hold(output(500)).await;
        db.settle(Settle { route, provider: Some(ProviderId(provider)), ..used(held.request, 100) }).await;
        db.one::<Micros>("SELECT provider_cost FROM requests ORDER BY id DESC LIMIT 1").await
    };
    assert_eq!(ours(None, 1).await, Micros::new(100 * 500_000), "from the price");
    db.sql("UPDATE routes SET cost = '{\"input\":1,\"output\":70}' WHERE id = 11").await;
    assert_eq!(ours(None, 2).await, Micros::new(100 * 70), "the route to that provider has its own");
    assert_eq!(ours(Some(11), 2).await, Micros::new(100 * 70));
    assert_eq!(ours(Some(1), 1).await, Micros::new(100 * 500_000));
    // It is stored, so a later change does not rewrite history.
    db.sql("UPDATE routes SET cost = '{\"input\":1,\"output\":9000}' WHERE id = 11").await;
    assert_eq!(
        db.one::<Micros>("SELECT sum(provider_cost) FROM usage_hours").await,
        Micros::new(2 * 100 * 500_000 + 2 * 100 * 70)
    );
    // A model whose cost nobody has typed in.
    let held = db.write(|tx| ledger::reserve(tx, &want_model(DEAR, output(500)))).await;
    let ledger::Admission::Reserved(held) = held else { panic!() };
    db.spend(held.request, 100).await;
    assert_eq!(db.one::<Micros>("SELECT provider_cost FROM requests ORDER BY id DESC LIMIT 1").await, Micros::ZERO);
    db.is_sound().await;
}

#[tokio::test]
async fn money_3_5_old_requests_go_and_their_totals_stay() {
    let db = Db::shop().await;
    db.write(|tx| {
        for _ in 0..1_203 {
            let ledger::Admission::Reserved(held) = ledger::reserve(tx, &want(output(1)))? else { panic!() };
            ledger::settle(tx, &used(held.request, 1))?;
        }
        Ok(())
    })
    .await;
    db.clock.advance(DAY * 399 + Duration::from_secs(3_600));
    db.request(5).await;
    let purged = purge::run(&db.store).await.unwrap();
    assert_eq!(db.one::<i64>("SELECT count(*) FROM requests").await, 1_204, "{purged:?}");
    db.is_sound().await;
    // The hour that was half over 400 days ago stays whole.
    db.clock.advance(DAY);
    let purged = purge::run(&db.store).await.unwrap();
    assert!(purged.contains(&("requests", 1_203)), "{purged:?}");
    assert_eq!(db.one::<i64>("SELECT count(*) FROM requests").await, 1);
    assert_eq!(db.one::<Micros>("SELECT sum(cost) FROM usage_hours").await, RP(1_208));
    assert_eq!(db.key().await.spent, RP(1_208));
    let from = db.store.settings().requests_from;
    assert_eq!(from.get() % 3_600_000, 0, "a full hour");
    db.is_sound().await;
    // A clock that is set back does not move it back.
    db.clock.set(at("2026-12-23T07:00:00Z"));
    purge::run(&db.store).await.unwrap();
    assert_eq!(db.store.settings().requests_from, from);
}

#[tokio::test]
async fn money_3_5_low_balance_is_told_once_until_the_balance_rises_again() {
    let db = Db::shop().await;
    db.write(|tx| ledger::set_cap(tx, KeyId(1), RP(900_000), CapPeriod::Total, tx.now())).await;
    let told = async || {
        let messages = db.write(|tx| outbox::take(tx, Channel::Email, 9)).await;
        messages
            .into_iter()
            .filter_map(|m| match m.notice {
                Notice::LowBalance { balance_idr_micro } => Some(balance_idr_micro),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    db.request(80_000).await;
    assert!(told().await.is_empty(), "Rp 20.000 is the level, not below it");
    db.request(1).await;
    assert_eq!(told().await, [RP(19_999)]);
    db.request(1_000).await;
    assert!(told().await.is_empty());
    db.clock.advance(Duration::from_secs(1));
    db.write(|tx| add_credit(tx, USER, RP(5_000))).await;
    db.request(4_500).await;
    assert_eq!(told().await, [RP(19_499)], "it had risen above the level in between");
    // The customer's own level.
    db.clock.advance(Duration::from_secs(1));
    db.write(|tx| ledger::set_low_level(tx, USER, RP(5_000))).await;
    db.request(10_000).await;
    assert!(told().await.is_empty());
    db.request(4_500).await;
    assert_eq!(told().await, [RP(4_999)]);
    db.write(|tx| ledger::set_low_level(tx, USER, Micros::ZERO)).await;
    db.request(4_999).await;
    assert!(told().await.is_empty(), "0 switches it off");
}

#[tokio::test]
async fn money_3_5_a_request_that_costs_nothing_tells_nobody_anything() {
    let db = Db::shop().await;
    db.write(|tx| ledger::set_low_level(tx, USER, RP(900_000))).await;
    let held = db.hold(output(500)).await;
    db.settle(Settle::new(held.request, Ending::Failed)).await;
    assert_eq!(db.one::<i64>("SELECT count(*) FROM outbox").await, 0);
}

#[tokio::test]
async fn money_3_5_credit_reaches_live_views_after_its_commit() {
    let db = Db::shop().await;
    let (_, mut live) = db.store.listen(USER).await.unwrap();
    let failed: Result<(), LedgerError> = db
        .store
        .write(|tx| {
            ledger::credit(tx, &credit(CreditFrom::Import { old_id: 1 }, 7))?;
            Err(LedgerError::Store(StoreError::Refused("something else failed")))
        })
        .await;
    assert!(failed.is_err());
    post(&db, credit(CreditFrom::Import { old_id: 2 }, 5)).await.unwrap();
    let Live::Balance { balance } = &*live.next().await.unwrap() else { panic!() };
    assert_eq!(balance.balance_idr_micro, RP(100_005), "the first event is the one that was committed");
}

/// Each invariant is broken by hand, past the ledger, and must be noticed.
#[tokio::test]
async fn money_3_5_every_invariant_notices_its_own_violation() {
    for (rule, sql) in [
        ("INV-1", "UPDATE wallets SET held = 5 WHERE user_id = 1"),
        ("INV-1", "DELETE FROM wallets WHERE user_id = 2"),
        ("INV-2", "UPDATE api_keys SET held = 5 WHERE id = 1"),
        ("INV-3", "UPDATE wallets SET balance = balance + 1 WHERE user_id = 1"),
        ("INV-3", "UPDATE usage_hours SET requests = requests + 1"),
        ("INV-3", "UPDATE usage_hours SET absorbed = absorbed + 1"),
        ("INV-3", "UPDATE requests SET tokens_read = 1, tokens_plain = 0"),
        ("INV-3", "DELETE FROM usage_hours"),
        ("INV-3", "INSERT INTO usage_hours (user_id, hour, key_id, model_id, provider_id, requests) VALUES (2, 0, 1, 1, 1, 1)"),
        ("INV-5", "UPDATE requests SET state = 'running'"),
        (
            "INV-6",
            "INSERT INTO ledger (user_id, at, kind, amount, balance_after, ref, actor) VALUES (1, 0, 'topup', 5, 5, 'TU-1', 'x')",
        ),
        (
            "INV-6",
            "INSERT INTO orders (id, user_id, method, provider, provider_mode, rupiah, state, credited, created_at,
                                 updated_at, expires_at)
             VALUES ('TU-2', 1, 'bank', 'tripay', 'sandbox', 5, 'credited', 5, 0, 0, 0)",
        ),
        (
            "INV-6",
            "INSERT INTO topup_codes (batch, name, code_hash, shown_last4, amount, state, created_at, created_by, used_by)
             VALUES ('b', 'n', zeroblob(32), 'abcd', 5, 'used', 0, 'x', 1)",
        ),
        ("INV-7", "UPDATE api_keys SET spent = spent + 1, spent_ever = spent_ever + 2 WHERE id = 1"),
        ("INV-7", "UPDATE api_keys SET cap_period = 'month', spent = spent - 1 WHERE id = 1"),
    ] {
        let db = Db::shop().await;
        db.request(100).await;
        db.is_sound().await;
        db.sql(sql).await;
        let found = rules(&db).await;
        assert!(found.contains(&rule), "{sql}: {found:?}");
    }
}

#[tokio::test]
async fn money_3_5_inv_4_is_also_a_rule_of_the_table() {
    let db = Db::shop().await;
    db.request(100).await;
    let result = db.store.write(|tx| Ok::<_, StoreError>(tx.execute("UPDATE requests SET hold_last = 1", ())?)).await;
    assert!(result.unwrap_err().constraint().is_some());
}

#[tokio::test]
async fn money_3_5_inv_5_and_inv_8_notice_holds_that_should_be_gone() {
    let db = Db::shop().await;
    let held = db.hold(output(100)).await;
    db.clock.advance(MINUTE * 75);
    db.is_sound().await;
    db.clock.advance(Duration::from_millis(1));
    let violations = db.read(ledger::check).await;
    assert_eq!(violations.len(), 1);
    assert_eq!(violations[0].to_string(), format!("INV-8: {} has held 100000000 for more than 75 minutes", held.id));
    db.sql("UPDATE requests SET state = 'ok'").await;
    assert!(rules(&db).await.contains(&"INV-5"));
}

#[tokio::test]
async fn money_3_5_open_holds_are_counted_for_the_measurements() {
    let db = Db::shop().await;
    assert_eq!(db.read(ledger::open_holds).await, (0, None));
    let first = db.hold(output(1)).await;
    db.clock.advance(MINUTE);
    db.hold(output(1)).await;
    assert_eq!(db.read(ledger::open_holds).await, (2, Some(first.started_at)));
}

#[tokio::test]
async fn money_3_6_a_payment_and_its_credit_are_one_transaction() {
    let db = Db::shop().await;
    let id = db.write(|tx| order(tx, 100_000)).await;
    // 64 callbacks and polls at once, each doing the whole thing.
    let tasks: Vec<_> = (0..64)
        .map(|n| {
            let store = db.store.clone();
            tokio::spawn(async move {
                store
                    .write(move |tx| {
                        let changed = tx.execute(
                            "UPDATE orders SET state = 'credited', credited = ?2, credited_at = ?3 WHERE id = ?1 AND state = 'pending'",
                            (id, RP(100_000), tx.now()),
                        )?;
                        if changed == 0 {
                            return Ok::<_, LedgerError>(false);
                        }
                        let posted = ledger::credit(tx, &credit(CreditFrom::Topup(id), 100_000))?;
                        let notice = Notice::PaymentCredited {
                            order_id: id,
                            amount_idr: 100_000,
                            balance_idr_micro: posted.balance_after,
                        };
                        outbox::push(tx, outbox::To::Customer(USER), &notice, &format!("paid:{id}"))?;
                        // Some of them die at the last moment.
                        if n % 3 == 0 { Err(StoreError::Refused("the machine stopped").into()) } else { Ok(true) }
                    })
                    .await
            })
        })
        .collect();
    let mut credited = 0;
    for task in tasks {
        credited += usize::from(matches!(task.await.unwrap(), Ok(true)));
    }
    assert_eq!(credited, 1);
    assert_eq!(db.wallet().await.balance, RP(200_000));
    assert_eq!(db.one::<i64>("SELECT count(*) FROM outbox").await, 1);
    db.is_sound().await;
}

#[test]
fn form_tokens_have_the_length_of_the_contract() {
    assert_eq!(random_base62(22).len(), 22);
}

#[tokio::test]
async fn money_3_5_a_key_that_nobody_used_for_400_days_still_adds_up() {
    let db = Db::shop().await;
    db.write(|tx| ledger::set_cap(tx, KeyId(1), RP(9_000), CapPeriod::Month, tx.now())).await;
    db.request(700).await;
    db.clock.advance(DAY * 402);
    purge::run(&db.store).await.unwrap();
    assert_eq!(db.one::<i64>("SELECT count(*) FROM requests").await, 0);
    assert_eq!(
        db.one::<Micros>("SELECT spent FROM api_keys").await,
        RP(700),
        "its month is over, but nobody has said so"
    );
    db.is_sound().await;
    db.sql("UPDATE api_keys SET spent = spent - 1").await;
    let violations = db.read(ledger::check).await;
    assert_eq!(violations.iter().map(|v| v.rule).collect::<Vec<_>>(), ["INV-7"]);
}

/// 3.5, INV-6 "and the other way round": credit taken back for a payment that does not exist.
#[tokio::test]
async fn money_3_5_a_reversal_without_its_payment_is_noticed() {
    let db = Db::shop().await;
    db.write(|tx| {
        let why = DebitFor::Reversal("TU-20261223-ABCDEF".parse().unwrap());
        ledger::debit(tx, &Debit { user: UserId(1), why, amount: RP(5_000), actor: "operator:rina".into() }).unwrap();
        Ok(())
    })
    .await;
    assert_eq!(rules(&db).await, ["INV-6"]);
}
