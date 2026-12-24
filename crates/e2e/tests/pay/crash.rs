//! `kill -9` between the provider's "paid" and our commit, and a provider that is switched off (E25).

use std::time::Duration;

use blance_e2e::{PATIENCE, Slot};
use blance_testkit::pay::Operation;
use blance_testkit::{Fault, Gate, eventually};
use rusqlite::Connection;

use crate::{ALL, By, MINUTE, Shop};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn e25_killed_after_the_provider_said_paid_and_before_the_commit_the_job_credits_once() {
    // At the same time: after a crash the next server waits until the dead one is given up.
    tokio::join!(killed(By::Tripay), killed(By::Duitku), killed(By::Oxapay));
}

async fn killed(by: By) {
    let mut shop = Shop::open(by).await;
    let order = shop.order().await;
    shop.till().pay(&order);
    let gate = Gate::new();
    shop.till().fault(Operation::Read, Fault::Hold(gate.clone()));
    let callback = shop.till().callback(&order);
    let told = tokio::spawn(async move { callback.try_send().await });
    gate.reached().await;
    // The provider was asked. Now somebody else writes to the database, so the server hears "paid" and cannot store it.
    let lock = Connection::open(shop.db.path()).unwrap();
    lock.execute_batch("PRAGMA busy_timeout = 5000; BEGIN IMMEDIATE").unwrap();
    gate.open();
    eventually(Duration::from_secs(4), || async { shop.till().last().status() == Some(200) }).await;
    shop.kill9(Slot::Blue).await;
    let told = told.await.unwrap();
    assert!(told.is_err() || told.unwrap().body != by.thanks(), "{by:?}: nobody was thanked for it");
    lock.execute_batch("ROLLBACK").unwrap();
    assert_eq!((shop.state(&order).await.as_str(), shop.balance().await), ("pending", 0), "{by:?}");

    shop.start_again(Slot::Blue).await;
    // It gets the jobs when the dead one is given up. Its first questions are enough: nothing waits for the end of the order.
    let has_jobs = || async { shop.log_text().matches("this server has the jobs").count() == 2 };
    eventually(PATIENCE * 2, has_jobs).await;
    shop.advance(3 * MINUTE).await;
    shop.is_state(&order, "credited").await;
    // The provider repeats what it could not deliver.
    assert_eq!(shop.tell(&order).await.body, by.thanks(), "{by:?}");
    assert_eq!((shop.balance().await, shop.count("ledger").await), (100_000, 1), "{by:?}");
    shop.is_sound().await;
}

#[tokio::test]
async fn e25_a_provider_that_is_switched_off_finishes_its_open_orders_and_takes_no_new_ones() {
    for by in ALL {
        let mut shop = Shop::open(by).await;
        let (called, found) = (shop.order().await, shop.order().await);
        shop.stop(Slot::Blue).await;
        let file = shop.folder().join("core.env");
        let settings = std::fs::read_to_string(&file).unwrap();
        let settings = settings
            .replace("PAY_PROVIDER='tripay'", "PAY_PROVIDER='none'")
            .replace("PAY_PROVIDER='duitku'", "PAY_PROVIDER='none'")
            .replace("CRYPTO_ENABLED='true'", "CRYPTO_ENABLED='false'");
        std::fs::write(&file, settings).unwrap();
        shop.start_again(Slot::Blue).await;
        let creations = || shop.till().deals().len();
        assert_eq!(creations(), 2);
        let page = shop.visitor.clone().get("/app/money").await;
        assert_eq!((page.status, page.count("input[name=method]")), (200, 0), "{by:?}");

        shop.till().pay(&called);
        assert_eq!(shop.tell(&called).await.body, by.thanks(), "{by:?}");
        shop.is_state(&called, "credited").await;
        shop.till().pay(&found);
        shop.advance(6 * MINUTE).await;
        shop.is_state(&found, "credited").await;
        assert_eq!((shop.balance().await, creations()), (200_000, 2), "{by:?}");
        shop.is_sound().await;
    }
}
