//! A copy of the database that is older than a payment (E27).

use blance_e2e::{PATIENCE, Slot};
use blance_testkit::eventually;
use rusqlite::Connection;

use crate::{By, MINUTE, Shop};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn e27_a_payment_newer_than_the_copy_is_reported_and_credited_once() {
    tokio::join!(restored(By::Tripay), restored(By::Duitku), restored(By::Oxapay));
}

async fn restored(by: By) {
    let mut shop = Shop::open(by).await;
    shop.stack.desk("dian").await;
    // One order stands in the copy as open, the other one is made after it. Both are paid after it.
    let known = shop.order().await;
    let folder = shop.folder().join("copy");
    let copy = folder.join("blance.db");
    shop.say(Slot::Blue, &["backup-into", copy.to_str().unwrap()]).await;
    shop.advance(5 * MINUTE).await;
    let newer = shop.order().await;
    for order in [&known, &newer] {
        shop.till().pay(order);
        assert_eq!(shop.tell(order).await.body, by.thanks());
        shop.is_state(order, "credited").await;
    }
    assert_eq!(shop.balance().await, 200_000);
    shop.stop(Slot::Blue).await;

    // The machine burns down, and the copy comes back.
    let said = shop.command_aside(&folder, &["after-restore", "dian"]).await.good();
    assert!(said.contains("until an owner lifts"), "{said}");
    shop.start_on(Slot::Green, &folder).await;
    let books = Connection::open(&copy).unwrap();
    let ask = |sql: String| -> i64 { books.query_row(&sql, (), |r| r.get(0)).unwrap() };
    let balance = || ask("SELECT sum(balance) / 1000000 FROM wallets".to_owned());
    // The job compares by itself. Duitku has no list of payments: there only a message about the newer one, which it
    // repeats when it is asked to, or a look at its portal tells of it.
    if by == By::Duitku {
        assert!(shop.tell(&newer).await.status < 500);
    }
    eventually(PATIENCE, || async {
        shop.advance(MINUTE).await;
        balance() == 100_000 && ask("SELECT count(*) FROM outbox WHERE kind = 'unknown_payment'".to_owned()) == 1
    })
    .await;

    // An operator finds the customer of the other one.
    let data = [("BLANCE_DATA", folder.to_str().unwrap())];
    let again = ["payments", "reconcile", "--since", "2026-12-23"];
    let said = shop.command_with(Slot::Green, &again, &data, "").await.good();
    assert!(said.contains(&newer) || by == By::Duitku, "{by:?}: {said}");
    let mut desk = shop.desk_on(Slot::Green, "citra", &folder).await;
    let page = desk.page("/money/unknown").await;
    assert!(page.words().contains(&newer), "{by:?}: {}", page.words());
    let assign = page.attr("a[href^='/money/unknown/assign']", "href").unwrap();
    desk.act(&assign, &[("customer", "budi"), ("note", "the receipt of the customer")]).await;
    assert_eq!(balance(), 200_000, "{by:?}");

    // However often it is compared or told again, nothing counts twice.
    shop.command_with(Slot::Green, &again, &data, "").await.good();
    for order in [&known, &newer] {
        assert!(shop.tell(order).await.status < 500);
    }
    shop.advance(10 * MINUTE).await;
    assert_eq!((balance(), ask("SELECT count(*) FROM ledger".to_owned())), (200_000, 2), "{by:?}");
    let doctor = shop.command_aside(&folder, &["doctor", "--json"]).await;
    assert_eq!((doctor.code, &doctor.json()["ok"]), (0, &serde_json::json!(true)), "{doctor:?}");
}
