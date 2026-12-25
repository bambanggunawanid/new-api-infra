//! Payments that the database does not know.

use blance_accounts::Role;
use blance_common::Id;
use blance_shapes::{Code, OrderState};
use blance_testkit::Fault;
use blance_testkit::pay::{Operation, PayState};

use crate::common::{Shop, code, form, new_form};

const LOST: &str = "TU-20261220-7K3QF9";

// PAR-219
#[tokio::test]
async fn payments_6_a_signed_callback_for_an_unknown_order_is_kept_and_told_once() {
    let shop = Shop::new().await;
    let rina = shop.operator("rina", Role::Staff).await;
    shop.tills.tripay.add(LOST, 250_000, PayState::Paid);
    for _ in 0..5 {
        let reply = shop.notify(shop.tills.tripay.callback(LOST), "tripay").await;
        assert_eq!((reply.status, reply.body.as_str()), (200, r#"{"success":false,"message":"Unknown transaction"}"#));
    }
    assert_eq!(shop.told().await, ["unknown_payment"]);
    // An end without money is kept, but nobody has to hear of it.
    shop.tills.tripay.add("INV-1", 5_000, PayState::Expired);
    shop.notify(shop.tills.tripay.callback("INV-1"), "tripay").await;
    assert_eq!(shop.told().await.len(), 0);

    let all = shop.pay.unknown_payments(&rina.visit).await.unwrap();
    assert_eq!(all.len(), 1);
    let payment = &all[0];
    assert_eq!((payment.order.as_str(), payment.amount, payment.is_ours), (LOST, Some(250_000), true));
    assert_eq!(payment.reference, shop.tills.tripay.deal(LOST).reference);
    assert_eq!(shop.count("ledger").await, 0);
}

#[tokio::test]
async fn payments_15_an_operator_gives_it_to_a_customer_and_it_never_counts_twice() {
    let shop = Shop::new().await;
    let (budi, sari) = (shop.customer("budi").await, shop.customer("sari").await);
    let rina = shop.operator("rina", Role::Staff).await;
    shop.tills.tripay.add(LOST, 2_500_000, PayState::Paid);
    shop.notify(shop.tills.tripay.callback(LOST), "tripay").await;
    let name = shop.pay.unknown_payments(&rina.visit).await.unwrap().remove(0).id;
    let give = |customer, form| shop.pay.assign_unknown(&name, customer, "Budi sent the receipt", &rina.visit, form);

    // Only what the provider confirms now.
    shop.tills.tripay.fault(Operation::Read, Fault::Close);
    assert_eq!(code(give(budi.id, "f").await), Code::ReceivedUnknown);
    shop.tills.tripay.set(LOST, PayState::Refunded);
    assert_eq!(code(give(budi.id, "f").await), Code::ReceivedUnknown);
    shop.tills.tripay.pay(LOST);
    assert_eq!(code(give(Id::random(), "f").await), Code::NotFound);

    let order = give(budi.id, "f").await.unwrap();
    assert_eq!((order.state, order.user, order.rupiah), (OrderState::Credited, budi.user, 2_500_000));
    assert_eq!(shop.balance(&budi).await, 2_500_000, "more than staff may give, but the provider confirmed it");
    assert_eq!(give(budi.id, "f").await.unwrap(), order, "the same form again");
    assert_eq!(give(sari.id, "g").await.unwrap().user, budi.user, "it belongs to somebody now");
    // The provider repeats itself.
    assert_eq!(shop.notify(shop.tills.tripay.callback(LOST), "tripay").await.body, r#"{"success":true}"#);
    assert_eq!((shop.balance(&budi).await, shop.balance(&sari).await), (2_500_000, 0));
    assert!(shop.pay.unknown_payments(&rina.visit).await.unwrap().is_empty());
    let row: String = shop.one("SELECT action || ' ' || target_id FROM audit_log").await;
    assert_eq!(row, format!("order.assigned {LOST}"));
    shop.is_sound().await;
}

#[tokio::test]
async fn unknown_crypto_and_duitku_payments_can_be_given_too() {
    let shop = Shop::new().await;
    let budi = shop.customer("budi").await;
    let rina = shop.operator("rina", Role::Staff).await;
    shop.tills.oxapay.add(LOST, 100_000, PayState::Paid);
    shop.tills.oxapay.receives(LOST, 9_000);
    shop.notify(shop.tills.oxapay.callback(LOST), "oxapay").await;
    let give = async |note| {
        let id = shop.pay.unknown_payments(&rina.visit).await.unwrap().remove(0).id;
        shop.pay.assign_unknown(&id, budi.id, note, &rina.visit, &form()).await.unwrap()
    };
    let order = give("same wallet").await;
    assert!(
        (89_990..=90_000).contains(&order.credited.whole_rupiah()),
        "only what arrived: {}",
        order.credited.whole_rupiah()
    );

    let other = "TU-20261221-ABCDEF";
    shop.tills.duitku.add(other, 60_000, PayState::Paid);
    shop.notify(shop.tills.duitku.callback(other), "duitku").await;
    give("receipt seen").await;
    assert_eq!(shop.balance(&budi).await, 60_000 + order.credited.whole_rupiah());
    shop.is_sound().await;
}

#[tokio::test]
async fn a_payment_of_another_shop_is_put_aside_for_good() {
    let shop = Shop::new().await;
    let rina = shop.operator("rina", Role::Staff).await;
    shop.tills.tripay.add("INV-77", 80_000, PayState::Paid);
    shop.notify(shop.tills.tripay.callback("INV-77"), "tripay").await;
    let found = shop.pay.unknown_payments(&rina.visit).await.unwrap();
    assert_eq!((found[0].order.as_str(), found[0].is_ours), ("INV-77", false));
    let assign = shop.pay.assign_unknown(&found[0].id, blance_common::Id::random(), "not ours", &rina.visit, "f").await;
    assert_eq!(code(assign), Code::InvalidRequest, "only our own order numbers can be given to somebody");
    let settle = |note| shop.pay.settle_unknown(&found[0].id, note, &rina.visit);
    assert_eq!(code(settle("").await), Code::NoteRequired);
    settle("the other shop").await.unwrap();
    assert_eq!(code(settle("the other shop").await), Code::NotFound);
    shop.told().await;
    shop.notify(shop.tills.tripay.callback("INV-77").change(|b| b["paid_at"] = 5.into()), "tripay").await;
    assert_eq!((shop.pay.unknown_payments(&rina.visit).await.unwrap().len(), shop.told().await.len()), (0, 0));
}

#[tokio::test]
async fn a_hundred_messages_without_money_do_not_hide_the_one_with_money() {
    let shop = Shop::new().await;
    let rina = shop.operator("rina", Role::Staff).await;
    let lost = "TU-20261220-7K3QF9";
    shop.tills.tripay.add(lost, 250_000, PayState::Waiting);
    for n in 0..100 {
        shop.notify(shop.tills.tripay.callback(lost).change(move |b| b["paid_at"] = n.into()), "tripay").await;
    }
    shop.tills.tripay.pay(lost);
    shop.notify(shop.tills.tripay.callback(lost), "tripay").await;
    let listed = shop.pay.unknown_payments(&rina.visit).await.unwrap().len();
    assert_eq!((shop.told().await.len(), listed), (1, 1), "(told, in the list)");
}

#[tokio::test]
async fn unknown_payments_with_empty_or_similar_numbers_are_told_one_by_one() {
    let shop = Shop::new().await;
    let rina = shop.operator("rina", Role::Staff).await;
    let send = async |till: &str, amount: i64, number: &str| {
        shop.tills.oxapay.add(till, amount, PayState::Paid);
        shop.notify(shop.tills.oxapay.callback(till).order(number), "oxapay").await;
    };
    // Invoices made by hand in the merchant's panel have no number of ours.
    send("a", 50_000, "").await;
    send("b", 70_000, "").await;
    let empty = (shop.pay.unknown_payments(&rina.visit).await.unwrap().len(), shop.told().await.len());
    // Numbers of another shop that look like phone numbers.
    send("c", 80_000, "081234567890").await;
    let all = shop.pay.unknown_payments(&rina.visit).await.unwrap();
    let third = all.iter().find(|p| p.order == "***90").unwrap();
    shop.pay.settle_unknown(&third.id, "the other shop", &rina.visit).await.unwrap();
    shop.told().await;
    send("d", 90_000, "081377777790").await;
    let third = (shop.pay.unknown_payments(&rina.visit).await.unwrap().len(), shop.told().await.len());
    assert_eq!((empty, third), ((2, 2), (3, 1)), "(in the list, told)");
}

#[tokio::test]
async fn a_long_message_about_an_unknown_payment_stays_in_the_list() {
    let shop = Shop::new().await;
    let rina = shop.operator("rina", Role::Staff).await;
    let lost = "TU-20261220-7K3QF9";
    shop.tills.tripay.add(lost, 250_000, PayState::Paid);
    let long = shop.tills.tripay.callback(lost).change(|b| b["payment_method_code"] = "x".repeat(20_000).into());
    shop.notify(long, "tripay").await;
    assert_eq!(
        (shop.told().await.len(), shop.pay.unknown_payments(&rina.visit).await.unwrap().len()),
        (1, 1),
        "(told, in the list)"
    );
}

#[tokio::test]
async fn an_unknown_payment_with_a_fee_for_the_customer_gives_only_the_order() {
    let shop = Shop::new().await;
    let budi = shop.customer("budi").await;
    let rina = shop.operator("rina", Role::Staff).await;
    let lost = "TU-20261220-7K3QF9";
    shop.tills.tripay.add(lost, 104_250, PayState::Paid);
    shop.tills.tripay.reads_as(lost, |data| data["fee_customer"] = 4_250.into());
    shop.notify(shop.tills.tripay.callback(lost), "tripay").await;
    let id = shop.pay.unknown_payments(&rina.visit).await.unwrap().remove(0).id;
    shop.pay.assign_unknown(&id, budi.id, "receipt seen", &rina.visit, new_form()).await.unwrap();
    assert_eq!(shop.balance(&budi).await, 100_000, "104.250 with a fee of 4.250");
}
