use std::time::Instant;

use blance_money::{Micros, text};
use blance_shapes::KeyState;
use blance_store::{facts, ledger};
use blance_testkit::TestDb;

#[tokio::test]
async fn the_account_of_the_designs_has_its_numbers() {
    let start = Instant::now();
    let db = TestDb::new();
    let sample = db.sample().await;
    let took = start.elapsed();
    db.is_sound().await;
    assert_eq!(db.store.now().rfc3339(), "2026-12-23T09:54:30.000Z");
    let user = sample.rina.user;
    let facts = db.read(move |c| facts::of(c, user)).await;
    let shown = |amount: Micros| text::rupiah(amount).replace('\u{a0}', " ");
    assert_eq!(shown(facts.balance.balance_idr_micro), "Rp 202.268");
    assert_eq!((shown(facts.balance.held_idr_micro), facts.balance.running_requests), ("Rp 2.880".to_owned(), 3));
    let keys: Vec<_> = facts.keys.iter().map(|k| (k.name.as_str(), k.state, shown(k.left_idr_micro))).collect();
    let left = |n: usize| keys[n].2.as_str();
    assert_eq!((keys[0].0, keys[0].1, left(0)), ("analytics-worker", KeyState::Unused, "Rp 163.000"));
    assert_eq!((keys[1].0, keys[1].1), ("batch-import", KeyState::AtCap));
    assert_eq!((keys[2].0, keys[2].1, left(2)), ("my-app", KeyState::Working, "Rp 16.170"));
    assert_eq!((keys[3].0, keys[3].1, left(3)), ("mobile-app-test", KeyState::Paused, "Rp 391"));
    assert_eq!((keys[4].0, keys[4].1, left(4)), ("staging", KeyState::NearCap, "Rp 3.749"));
    assert_eq!((keys[5].0, keys[5].1, left(5)), ("production-backend", KeyState::Working, "Rp 109.536"));
    let week = "SELECT count(*) FROM requests WHERE state <> 'running' AND started_at >= 1797440400000";
    let refused = db.one::<i64>("SELECT sum(count) FROM refusals").await;
    assert_eq!((db.one::<i64>(week).await + refused, refused), (4_402, 22));
    let spent = db.one::<i64>("SELECT sum(cost) FROM usage_hours WHERE hour >= 1797440400000").await;
    assert_eq!(shown(Micros::new(spent)), "Rp 188.204");
    assert!(took.as_secs() < 20, "{took:?}");
    eprintln!("the sample took {took:?}");
}

#[tokio::test]
async fn a_large_service_adds_up() {
    let db = TestDb::new();
    let before = db.store.now();
    let start = Instant::now();
    let large = db.large(20_000).await;
    eprintln!("20 000 requests took {:?}", start.elapsed());
    assert_eq!(db.store.now(), before);
    assert_eq!(db.one::<i64>("SELECT count(*) FROM requests WHERE state <> 'running'").await, 20_000);
    assert_eq!(db.one::<i64>("SELECT count(*) FROM requests WHERE state = 'running'").await, 2);
    db.is_sound().await;
    let user = large.buyers[0].user;
    assert!(db.read(move |c| ledger::wallet(c, user)).await.balance > Micros::rupiah(1_000_000));
}
