//! After a restore the database is older than the money (E27).

use blance_accounts::Role;
use blance_pay::{ask_for_reconcile, is_waiting_for_reconcile};
use blance_shapes::Code;
use blance_store::names::PayProvider;
use blance_testkit::Fault;
use blance_testkit::pay::{Operation, PayState};

use crate::common::{HOUR, MINUTE, Shop, bank, code, form, from};

#[tokio::test]
async fn e27_a_payment_newer_than_the_backup_is_found_and_credited_once() {
    let shop = Shop::new().await;
    let budi = shop.customer("budi").await;
    let rina = shop.operator("rina", Role::Staff).await;
    let known = shop.waiting(&budi).await;
    let backup = shop.store.now();
    shop.later(5 * MINUTE);
    // Both were paid after the backup was made; the second order was even made after it.
    shop.tills.tripay.pay(known.as_str());
    let lost = "TU-20261223-7K3QF9";
    shop.tills.tripay.add(lost, 50_000, PayState::Paid);
    shop.tills.tripay.add("TU-20261223-222222", 50_000, PayState::Waiting);
    shop.tills.tripay.add("INV-9", 50_000, PayState::Paid);
    let coin = "TU-20261223-ABCDEF";
    shop.tills.oxapay.add(coin, 70_000, PayState::Paid);
    shop.write(move |tx| ask_for_reconcile(tx, backup)).await;

    // Until the comparison is done nobody starts a payment.
    assert_eq!(code(shop.start(&budi, bank(50_000)).await), Code::PaymentsPaused);
    let network = from("ID");
    let options = shop.pay.options(&blance_pay::Visitor { network: &network, customer: None }).await.unwrap();
    assert!(options.is_paused);

    let job = shop.pay.jobs().remove(2);
    assert_eq!((job.run)(shop.store.now()).await, Ok(()));
    assert_eq!(shop.balance(&budi).await, 100_000, "the order that was known");
    let told = shop.told().await;
    assert_eq!(told, ["payment_credited", "unknown_payment", "unknown_payment"]);
    assert!(shop.start(&budi, bank(50_000)).await.is_ok(), "the doors are open again");

    let unknown = shop.pay.unknown_payments(&rina.visit).await.unwrap();
    let mut orders: Vec<&str> = unknown.iter().map(|u| u.order.as_str()).collect();
    orders.sort_unstable();
    assert_eq!(orders, [lost, coin]);
    let id = &unknown.iter().find(|u| u.order == lost).unwrap().id;
    shop.pay.assign_unknown(id, budi.id, "receipt", &rina.visit, "f1").await.unwrap();
    // As often as somebody wants: nothing counts twice.
    let report = shop.pay.reconcile(backup).await.unwrap();
    assert_eq!((report.unknown.as_slice(), report.found), ([coin.to_owned()].as_slice(), 0));
    assert_eq!(report.without_list, [PayProvider::Duitku], "its portal is compared by hand");
    assert_eq!((shop.balance(&budi).await, shop.told().await.contains(&"unknown_payment")), (150_000, false));
    shop.is_sound().await;
}

#[tokio::test]
async fn a_list_finds_an_order_whose_answer_was_lost() {
    let shop = Shop::new().await;
    let budi = shop.customer("budi").await;
    let begin = shop.store.now();
    shop.pay.channels(100_000, MINUTE).await.unwrap();
    shop.tills.tripay.fault(Operation::Create, Fault::LoseAnswer);
    assert!(shop.start(&budi, bank(100_000)).await.is_err());
    let id: String = shop.one("SELECT id FROM orders").await;
    shop.tills.tripay.pay(&id);
    let report = shop.pay.reconcile(begin).await.unwrap();
    assert_eq!((report.found, report.problems.len()), (1, 0));
    assert_eq!(shop.balance(&budi).await, 100_000);
}

#[tokio::test]
async fn the_doors_stay_closed_until_every_list_was_read_or_an_owner_decides() {
    let shop = Shop::new().await;
    let budi = shop.customer("budi").await;
    let ayu = shop.operator("ayu", Role::Owner).await;
    let begin = shop.store.now();
    shop.write(move |tx| ask_for_reconcile(tx, begin)).await;
    shop.tills.oxapay.always(Operation::List, Fault::Status(500, String::new()));
    let job = shop.pay.jobs().remove(2);
    let error = (job.run)(shop.store.now()).await.unwrap_err();
    assert!(error.contains("the list of oxapay could not be read"), "{error}");
    assert_eq!(code(shop.start(&budi, bank(50_000)).await), Code::PaymentsPaused);
    // A comparison from a later moment is not the one that was asked for.
    shop.tills.oxapay.heal();
    shop.pay.reconcile(begin.plus(HOUR)).await.unwrap();
    assert_eq!(code(shop.start(&budi, bank(50_000)).await), Code::PaymentsPaused);
    shop.pay.stop_waiting_for_reconcile("compared with the portal", &ayu.visit).await.unwrap();
    assert!(shop.start(&budi, bank(50_000)).await.is_ok());
    assert_eq!(shop.one::<String>("SELECT action FROM audit_log").await, "payments.not_compared");
    shop.pay.stop_waiting_for_reconcile("nothing waits any more", &ayu.visit).await.unwrap();
    assert_eq!(shop.count("audit_log").await, 1);
}

#[tokio::test]
async fn long_lists_are_read_page_by_page_and_only_as_far_as_needed() {
    let shop = Shop::new().await;
    for n in 0..60 {
        shop.tills.tripay.add(&format!("OLD-{n}"), 10_000, PayState::Paid);
    }
    shop.later(HOUR);
    let begin = shop.store.now();
    for n in 0..120 {
        shop.tills.tripay.add(&format!("NEW-{n}"), 10_000, PayState::Paid);
        shop.tills.oxapay.add(&format!("NEW-{n}"), 10_000, PayState::Paid);
    }
    let report = shop.pay.reconcile(begin).await.unwrap();
    assert_eq!(report.listed, 240);
    let pages = |calls: Vec<blance_testkit::Call>, path: &str| calls.iter().filter(|c| c.path.ends_with(path)).count();
    assert_eq!(
        pages(shop.tills.tripay.seen(), "/merchant/transactions"),
        4,
        "three with new ones, one with old ones only"
    );
    assert_eq!(pages(shop.tills.oxapay.seen(), "/payment"), 2);
    assert_eq!(shop.count("order_payloads").await, 0, "{}", form().len());
}

#[tokio::test]
async fn the_doors_do_not_open_after_a_restore_while_duitku_refuses_every_question() {
    let shop = Shop::with(&[("PAY_PROVIDER", "duitku")]).await;
    let budi = shop.customer("budi").await;
    let id = shop.waiting(&budi).await;
    let backup = shop.store.now();
    shop.tills.duitku.pay(id.as_str());
    shop.later(5 * MINUTE);
    shop.write(move |tx| ask_for_reconcile(tx, backup)).await;
    shop.tills.duitku.always(Operation::Read, Fault::Status(401, r#"{"Message":"Wrong signature"}"#.to_owned()));
    let report = shop.pay.reconcile(backup).await.unwrap();
    let waits = shop.read(is_waiting_for_reconcile).await;
    assert!(waits, "it counts as done: {report:?}, the paid order is {}", shop.state(id).await);
}

#[tokio::test]
async fn a_restore_finds_crypto_that_was_underpaid_or_accepted_by_hand() {
    let shop = Shop::new().await;
    let backup = shop.store.now();
    shop.later(MINUTE);
    shop.tills.oxapay.add("TU-20261223-ABCDEF", 70_000, PayState::Paid);
    shop.tills.oxapay.add("TU-20261223-ABCDEG", 80_000, PayState::Underpaid);
    shop.tills.oxapay.add("TU-20261223-ABCDEH", 90_000, PayState::ManuallyAccepted);
    let report = shop.pay.reconcile(backup).await.unwrap();
    assert_eq!(report.unknown.len(), 3, "{report:?}");
}
