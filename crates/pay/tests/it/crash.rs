//! The process is killed between the provider's "paid" and the commit (E25).

use std::process::{Command, Stdio};
use std::time::Duration;

use blance_common::{Env, Stop, TestClock};
use blance_pay::{Config, Deps, Pay};
use blance_store::names::PayProvider;
use blance_store::{Options, Store, new_instance};
use blance_testkit::pay::Operation;
use blance_testkit::{TestDb, eventually};
use rusqlite::Connection;

use crate::common::{MINUTE, Shop};

const FILE: &str = "PAY_CRASH_TEST_FILE";
const TILL: &str = "PAY_CRASH_TEST_TILL";

fn questions(shop: &Shop) -> usize {
    shop.tills.tripay.seen().iter().filter(|call| call.path.ends_with("/transaction/detail")).count()
}

#[tokio::test]
async fn e25_killed_between_the_answer_and_the_commit_the_job_credits_once() {
    let shop = Shop::new().await;
    let budi = shop.customer("budi").await;
    let id = shop.waiting(&budi).await;
    shop.tills.tripay.pay(id.as_str());
    shop.later(3 * MINUTE);

    // Somebody holds the write lock, so the other process gets the answer "paid" and cannot store it.
    let lock = Connection::open(shop.path()).unwrap();
    lock.execute_batch("PRAGMA busy_timeout = 5000; BEGIN IMMEDIATE").unwrap();
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "crash::the_process_that_is_killed", "--nocapture", "--ignored"])
        .env(FILE, shop.path())
        .env(TILL, shop.tills.tripay.base_url())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    eventually(Duration::from_secs(8), async || questions(&shop) == 1).await;
    child.kill().unwrap();
    child.wait().unwrap();
    lock.execute_batch("ROLLBACK").unwrap();
    assert_eq!((shop.state(id).await.as_str(), shop.balance(&budi).await), ("pending", 0));

    assert_eq!(shop.pay.poll_due().await.credited, 1);
    assert_eq!((shop.balance(&budi).await, shop.count("ledger").await), (100_000, 1));
    shop.is_sound().await;
}

/// Runs only as the child of the test above.
#[tokio::test]
#[ignore = "a part of the test above, started by it"]
async fn the_process_that_is_killed() {
    let (Ok(file), Ok(till)) = (std::env::var(FILE), std::env::var(TILL)) else { return };
    let clock = TestClock::default();
    clock.advance(3 * MINUTE);
    let options = Options { masters: TestDb::masters(), clock: std::sync::Arc::new(clock), instance: new_instance() };
    let store = Store::open_existing(file, options).unwrap();
    let bases = serde_json::json!({"tripay": till}).to_string();
    let config = Config::from_env(&Env::from_pairs([
        ("SITE_URL", "https://example.com"),
        ("PAY_PROVIDER", "tripay"),
        ("TRIPAY_MERCHANT_CODE", "T0001"),
        ("TRIPAY_API_KEY", "DEV-mock-api-key"),
        ("TRIPAY_PRIVATE_KEY", "mock-private-key"),
        ("PAY_TEST_BASE_URLS", bases.as_str()),
    ]))
    .unwrap();
    let pay = Pay::new(Deps { store, config, stop: Stop::new() }).unwrap();
    assert!(pay.config().mode(PayProvider::Tripay).is_some());
    pay.poll_due().await;
}

#[tokio::test]
async fn a_busy_database_delays_the_credit_and_does_not_lose_it() {
    let shop = Shop::new().await;
    let budi = shop.customer("budi").await;
    let id = shop.waiting(&budi).await;
    let gate = blance_testkit::Gate::new();
    shop.tills.tripay.pay(id.as_str());
    shop.tills.tripay.fault(Operation::Read, blance_testkit::Fault::Hold(gate.clone()));
    let callback = shop.tills.tripay.callback(id.as_str()).to(&shop.webhook("tripay"));
    let task = tokio::spawn(async move { callback.send().await });
    gate.reached().await;
    let lock = Connection::open(shop.path()).unwrap();
    lock.execute_batch("PRAGMA busy_timeout = 5000; BEGIN IMMEDIATE").unwrap();
    gate.open();
    // The write waits for five seconds and gives up; the next try succeeds.
    tokio::time::sleep(Duration::from_millis(5_300)).await;
    lock.execute_batch("ROLLBACK").unwrap();
    assert_eq!(task.await.unwrap().body, r#"{"success":true}"#);
    assert_eq!(shop.balance(&budi).await, 100_000);
    shop.is_sound().await;
}
