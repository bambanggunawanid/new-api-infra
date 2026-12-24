//! Decisions of operators: what they add, when a fresh code is needed, and how much staff may give.

use blance_accounts::{Role, verify_audit};
use blance_common::OrderId;
use blance_money::Micros;
use blance_pay::{Decision, NewCodes, Outcome, PayError};
use blance_shapes::{Code, Notice, OrderState};
use blance_testkit::Buyer;
use blance_testkit::pay::PayState;
use futures_util::future::join_all;

use crate::common::{HOUR, MINUTE, Shop, bank, code, new_form};

const WHY: &str = "The bank shows the transfer.";

/// A crypto order of Rp 100.000 of which only a part arrived.
async fn short(shop: &Shop, buyer: &Buyer, ten_thousandths: i64) -> OrderId {
    let id = shop.waiting_crypto(buyer).await;
    shop.tills.oxapay.receives(id.as_str(), ten_thousandths);
    shop.tills.oxapay.pay(id.as_str());
    shop.notify(shop.tills.oxapay.callback(id.as_str()), "oxapay").await;
    assert_eq!(shop.state(id).await, "needs_review");
    id
}

async fn expired(shop: &Shop, buyer: &Buyer) -> OrderId {
    let id = shop.waiting(buyer).await;
    shop.later(66 * MINUTE);
    shop.pay.poll_due().await;
    assert_eq!(shop.state(id).await, "expired");
    id
}

// PAR-127, PAR-129, PAR-130
#[tokio::test]
async fn e23_a_review_is_decided_three_ways() {
    let shop = Shop::new().await;
    let budi = shop.customer("budi").await;
    let rina = shop.operator("rina", Role::Staff).await;
    let decide = |id, decision| shop.pay.decide(id, decision, WHY, &rina.visit, Some(rina.step_up()), new_form());

    let whole = short(&shop, &budi, 9_000).await;
    let order = decide(whole, Decision::Whole).await.unwrap();
    assert_eq!((order.state, order.credited, order.review), (OrderState::Credited, Micros::rupiah(100_000), None));
    assert_eq!(shop.balance(&budi).await, 100_000);

    let part = short(&shop, &budi, 9_000).await;
    let arrived = shop.pay.file(part, &rina.visit).await.unwrap().order.arrived().unwrap();
    assert!((89_990..=90_000).contains(&arrived), "{arrived}");
    assert_eq!(
        code(decide(part, Decision::Arrived { rupiah: 100_000 }).await),
        Code::OrderChanged,
        "not what is known"
    );
    let order = decide(part, Decision::Arrived { rupiah: arrived }).await.unwrap();
    assert_eq!(order.credited, Micros::rupiah(arrived));
    assert_eq!(shop.balance(&budi).await, 100_000 + arrived);

    let closed = short(&shop, &budi, 9_000).await;
    let order = decide(closed, Decision::Close { linked: None }).await.unwrap();
    assert_eq!((order.state, order.credited), (OrderState::Closed, Micros::ZERO));
    assert_eq!(code(decide(closed, Decision::Close { linked: None }).await), Code::NotDecidable);
    // Reopening is a decision, too, and answers the alert.
    shop.notify(shop.tills.oxapay.callback(closed.as_str()), "oxapay").await;
    assert!(!shop.text(closed, "alert").await.is_empty());
    let order = decide(closed, Decision::Whole).await.unwrap();
    assert_eq!((order.state, order.alert), (OrderState::Credited, None));

    let told: Vec<_> =
        shop.notices().await.into_iter().filter(|n| matches!(n, Notice::PaymentCredited { .. })).collect();
    assert_eq!(told.len(), 3, "the customer hears of every credit");
    assert_eq!(
        shop.one::<i64>("SELECT count(*) FROM audit_log WHERE action LIKE 'order.%' AND note_id IS NOT NULL").await,
        4
    );
    assert_eq!(shop.read(|c| verify_audit(c, None)).await.0, None);
    let file = shop.pay.file(closed, &rina.visit).await.unwrap();
    assert_eq!(file.events.last().unwrap().actor, "operator:rina");
    assert!(file.events.last().unwrap().note.contains(WHY) && !file.messages.is_empty());
    shop.is_sound().await;
}

#[tokio::test]
async fn payments_4_a_fresh_code_is_needed_only_for_what_no_provider_confirmed() {
    let shop = Shop::new().await;
    let budi = shop.customer("budi").await;
    let (rina, ayu) = (shop.operator("rina", Role::Staff).await, shop.operator("ayu", Role::Owner).await);
    let id = short(&shop, &budi, 9_000).await;
    let arrived = shop.pay.file(id, &rina.visit).await.unwrap().order.arrived().unwrap();
    let decide = |decision, step_up| shop.pay.decide(id, decision, WHY, &rina.visit, step_up, new_form());
    assert_eq!(code(decide(Decision::Whole, None).await), Code::StepUpRequired, "ten percent are not confirmed");
    assert_eq!(
        code(decide(Decision::Whole, Some(ayu.step_up())).await),
        Code::StepUpRequired,
        "the code of somebody else"
    );
    assert!(decide(Decision::Arrived { rupiah: arrived }, None).await.is_ok());

    let nothing = expired(&shop, &budi).await;
    let decide = |decision, step_up| shop.pay.decide(nothing, decision, WHY, &rina.visit, step_up, new_form());
    assert_eq!(code(decide(Decision::Arrived { rupiah: 100_000 }, Some(rina.step_up())).await), Code::ReceivedUnknown);
    assert_eq!(code(decide(Decision::Whole, None).await), Code::StepUpRequired);
    assert!(decide(Decision::Whole, Some(rina.step_up())).await.is_ok());
    shop.is_sound().await;
}

#[tokio::test]
async fn security_8_staff_give_at_most_a_million_a_day_without_a_payment() {
    let shop = Shop::new().await;
    shop.set("pay.open_orders", serde_json::json!(50)).await;
    let budi = shop.customer("budi").await;
    let (rina, ayu) = (shop.operator("rina", Role::Staff).await, shop.operator("ayu", Role::Owner).await);
    let mut ids = Vec::new();
    for _ in 0..4 {
        ids.push(shop.order_with(&budi, |new| (new.rupiah, new.state) = (400_000, "expired")).await);
    }
    // All at once: the sum is read in the transaction that gives.
    let decide = |id| shop.pay.decide(id, Decision::Whole, WHY, &rina.visit, Some(rina.step_up()), new_form());
    let results = join_all(ids.iter().map(|id| decide(*id))).await;
    assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 2);
    let refused = results.into_iter().find_map(Result::err).unwrap();
    assert_eq!(refused, PayError::StaffLimit(Micros::rupiah(200_000)));
    let left = ids.iter().copied();
    let mut open = Vec::new();
    for id in left {
        if shop.state(id).await == "expired" {
            open.push(id);
        }
    }
    // What the provider has confirmed does not count, and an owner has no limit.
    let paid = short(&shop, &budi, 9_000).await;
    assert!(decide(paid).await.is_ok(), "only ten percent of it are a gift");
    let owner = shop.pay.decide(open[0], Decision::Whole, WHY, &ayu.visit, Some(ayu.step_up()), "f-owner").await;
    assert!(owner.is_ok());
    shop.later(10 * HOUR);
    assert!(decide(open[1]).await.is_ok(), "a new day in Jakarta");
    shop.is_sound().await;
}

#[tokio::test]
async fn money_that_went_back_is_not_money_that_arrived() {
    let shop = Shop::new().await;
    let budi = shop.customer("budi").await;
    let rina = shop.operator("rina", Role::Staff).await;
    let id = short(&shop, &budi, 9_000).await;
    shop.tills.oxapay.set(id.as_str(), PayState::Refunded);
    shop.notify(shop.tills.oxapay.callback(id.as_str()), "oxapay").await;
    assert!(shop.text(id, "alert").await.contains("paid back"));
    let decide = |decision, step_up| shop.pay.decide(id, decision, WHY, &rina.visit, step_up, new_form());
    assert_eq!(code(decide(Decision::Arrived { rupiah: 90_000 }, Some(rina.step_up())).await), Code::ReceivedUnknown);
    assert_eq!(code(decide(Decision::Whole, None).await), Code::StepUpRequired);
}

#[tokio::test]
async fn payments_13_already_added_by_hand_points_to_the_entry() {
    let shop = Shop::new().await;
    let (budi, sari) = (shop.customer("budi").await, shop.customer("sari").await);
    let rina = shop.operator("rina", Role::Staff).await;
    shop.credit(budi.user, Micros::rupiah(100_000)).await;
    shop.credit(sari.user, Micros::rupiah(100_000)).await;
    let entry =
        async |buyer: &Buyer| shop.one::<i64>(format!("SELECT id FROM ledger WHERE user_id = {}", buyer.user.0)).await;
    let (right, wrong) = (entry(&budi).await, entry(&sari).await);
    let (first, second) = (expired(&shop, &budi).await, expired(&shop, &budi).await);
    let close = |id, linked| {
        let decision = Decision::Close { linked: Some(linked) };
        shop.pay.decide(id, decision, WHY, &rina.visit, None, new_form())
    };
    assert_eq!(code(close(first, wrong).await), Code::LedgerEntryInvalid, "of another customer");
    assert_eq!(code(close(first, 999).await), Code::LedgerEntryInvalid);
    assert_eq!(close(first, right).await.unwrap().linked_ledger_id, Some(right));
    assert_eq!(code(close(second, right).await), Code::LedgerEntryInvalid, "one entry for one payment");
    assert_eq!(shop.balance(&budi).await, 100_000);
}

#[tokio::test]
async fn a_decision_needs_a_note_a_form_and_an_order_that_can_be_decided() {
    let shop = Shop::new().await;
    let budi = shop.customer("budi").await;
    let ayu = shop.operator("ayu", Role::Owner).await;
    let waiting = shop.waiting(&budi).await;
    let decide = |id, note: &'static str, form: &'static str| {
        shop.pay.decide(id, Decision::Whole, note, &ayu.visit, Some(ayu.step_up()), form)
    };
    assert_eq!(code(decide(waiting, "  x ", "f").await), Code::NoteRequired);
    assert_eq!(code(decide(waiting, WHY, "").await), Code::InvalidRequest);
    assert_eq!(code(decide(waiting, WHY, "f").await), Code::NotDecidable);
    assert_eq!(code(decide(OrderId::new(shop.store.now()), WHY, "f").await), Code::NotFound);

    // The same form twice: one credit. Another decision on it: refused.
    let id = expired(&shop, &budi).await;
    let results = join_all((0..8).map(|_| decide(id, WHY, "double-click"))).await;
    assert!(results.iter().all(|r| r.as_ref().unwrap().state == OrderState::Credited));
    assert_eq!(code(decide(id, "Another reason", "double-click").await), Code::IdempotencyConflict);
    assert_eq!((shop.balance(&budi).await, shop.count("audit_log").await), (100_000, 1));
    shop.is_sound().await;
}

#[tokio::test]
async fn a_payment_that_arrives_while_an_operator_decides_counts_once() {
    let shop = Shop::new().await;
    let budi = shop.customer("budi").await;
    let ayu = shop.operator("ayu", Role::Owner).await;
    for round in 0..5 {
        let id = expired(&shop, &budi).await;
        let form = new_form();
        let decision = shop.pay.decide(id, Decision::Whole, WHY, &ayu.visit, Some(ayu.step_up()), form);
        let (_, reply) = futures_util::future::join(decision, shop.paid(id)).await;
        assert_eq!(reply.status, 200);
        assert_eq!((shop.state(id).await.as_str(), shop.balance(&budi).await), ("credited", (round + 1) * 100_000));
    }
    shop.is_sound().await;
}

#[tokio::test]
async fn par_128_an_operator_can_ask_again_about_every_order() {
    let shop = Shop::new().await;
    let budi = shop.customer("budi").await;
    let rina = shop.operator("rina", Role::Staff).await;
    let id = shop.waiting(&budi).await;
    assert_eq!(shop.pay.recheck(id, &rina.visit).await.unwrap(), Outcome::Waiting);
    shop.tills.tripay.pay(id.as_str());
    assert_eq!(shop.pay.recheck(id, &rina.visit).await.unwrap(), Outcome::Credited);
    assert_eq!(shop.pay.recheck(id, &rina.visit).await.unwrap(), Outcome::Unchanged);
    shop.tills.tripay.set(id.as_str(), PayState::Refunded);
    assert_eq!(shop.pay.recheck(id, &rina.visit).await.unwrap(), Outcome::Alert);
    let never = shop.order_with(&budi, |new| (new.state, new.provider_ref) = ("failed", None)).await;
    assert_eq!(shop.pay.recheck(never, &rina.visit).await.unwrap(), Outcome::NoReference);
    assert_eq!(code(shop.pay.recheck(OrderId::new(shop.store.now()), &rina.visit).await), Code::NotFound);
    let row: String = shop.one("SELECT actor FROM order_events WHERE to_state = 'credited'").await;
    assert_eq!(row, "operator:rina", "the trail says who asked");
    let row: String = shop.one("SELECT actor FROM ledger").await;
    assert_eq!(row, "payment:tripay", "the money came from the provider");
}

#[tokio::test]
async fn payments_13_an_order_already_added_by_hand_is_not_credited_a_second_time() {
    let shop = Shop::new().await;
    let budi = shop.customer("budi").await;
    let (rina, dodi) = (shop.operator("rina", Role::Staff).await, shop.operator("dodi", Role::Staff).await);
    let id = shop.waiting(&budi).await;
    shop.later(66 * MINUTE);
    shop.pay.poll_due().await;
    // The customer shows a receipt; one operator adds the money by hand and closes the order with that entry.
    shop.credit(budi.user, Micros::rupiah(100_000)).await;
    let row: i64 = shop.one("SELECT id FROM ledger").await;
    shop.pay.decide(id, Decision::Close { linked: Some(row) }, WHY, &rina.visit, None, new_form()).await.unwrap();
    // The provider reports the same payment at last. A second operator does what the alert says.
    shop.paid(id).await;
    let alert = shop.text(id, "alert").await;
    let second = shop.pay.decide(id, Decision::Arrived { rupiah: 100_000 }, WHY, &dodi.visit, None, new_form()).await;
    assert_eq!(
        shop.balance(&budi).await,
        100_000,
        "one payment of Rp 100.000; the second decision without a code: {:?}; the alert said: {alert}",
        second.map(|o| (o.state, o.linked_ledger_id))
    );
}

#[tokio::test]
async fn security_8_staff_cannot_give_the_whole_order_for_an_invoice_of_a_tenth() {
    let shop = Shop::new().await;
    let budi = shop.customer("budi").await;
    let rina = shop.operator("rina", Role::Staff).await;
    let id =
        shop.pay.start(&budi.customer, crate::common::crypto(5_000_000), &crate::common::from("SG")).await.unwrap().id;
    shop.tills.oxapay.pay(id.as_str());
    shop.tills.oxapay.reads_as(id.as_str(), |data| data["amount"] = 50_000.into());
    shop.notify(shop.tills.oxapay.callback(id.as_str()), "oxapay").await;
    let review = shop.text(id, "review_reason").await;
    let arrived = shop.pay.file(id, &rina.visit).await.unwrap().order.arrived();
    let given = shop.pay.decide(id, Decision::Whole, WHY, &rina.visit, None, new_form()).await;
    assert!(
        given.is_err() && arrived.is_none_or(|a| a <= 50_000),
        "{review}: the invoice is Rp 50.000, 'arrived' {arrived:?}; staff without a code gave {} above the limit of Rp 1.000.000 a day",
        shop.balance(&budi).await
    );
}

#[tokio::test]
async fn security_8_what_the_provider_does_not_confirm_any_more_is_not_confirmed() {
    let mut gave = Vec::new();
    for state in [PayState::Failed, PayState::Expired, PayState::Waiting, PayState::Refunded] {
        let shop = Shop::new().await;
        let budi = shop.customer("budi").await;
        let rina = shop.operator("rina", Role::Staff).await;
        let id = shop.start(&budi, bank(3_000_000)).await.unwrap().id;
        shop.tills.tripay.reads_as(id.as_str(), |data| data["amount"] = 2_999_999.into());
        shop.paid(id).await;
        assert_eq!(shop.state(id).await, "needs_review");
        shop.tills.tripay.set(id.as_str(), state);
        shop.pay.recheck(id, &rina.visit).await.unwrap();
        let word = shop.text(id, "provider_state").await;
        let given =
            shop.pay.decide(id, Decision::Arrived { rupiah: 2_999_999 }, WHY, &rina.visit, None, new_form()).await;
        if given.is_ok() {
            gave.push(format!("the provider says {word}: staff without a code gave {}", shop.balance(&budi).await));
        }
    }
    assert!(gave.is_empty(), "{gave:?}");
}

#[tokio::test]
async fn security_8_staff_stay_below_a_million_whatever_the_way() {
    let shop = Shop::new().await;
    let budi = shop.customer("budi").await;
    let (rina, ayu) = (shop.operator("rina", Role::Staff).await, shop.operator("ayu", Role::Owner).await);
    let old = async |rupiah: i64| shop.order_with(&budi, |new| (new.rupiah, new.state) = (rupiah, "expired")).await;
    let give = async |id, code| {
        let code = if code { Some(rina.step_up()) } else { None };
        shop.pay.decide(id, Decision::Whole, WHY, &rina.visit, code, new_form()).await
    };
    assert!(give(old(1_000_001).await, true).await.is_err(), "one rupiah too much");
    let whole = old(1_000_000).await;
    assert!(give(whole, false).await.is_err(), "without a code");
    assert!(give(whole, true).await.is_ok());
    // Taking it back makes no new room, neither does asking the provider again, nor another code of somebody else.
    let all = Micros::rupiah(1_000_000);
    let back = shop.pay.reverse(whole, all, Micros::ZERO, WHY, &rina.visit, rina.step_up(), new_form()).await;
    assert_eq!(code(back), Code::OwnerRequired, "taking credit is for owners");
    shop.pay.reverse(whole, all, Micros::ZERO, WHY, &ayu.visit, ayu.step_up(), new_form()).await.unwrap();
    let _ = shop.pay.recheck(whole, &rina.visit).await;
    let next = old(20_000).await;
    assert!(give(next, true).await.is_err());
    let foreign = shop.pay.decide(next, Decision::Whole, WHY, &rina.visit, Some(ayu.step_up()), new_form()).await;
    assert!(foreign.is_err());
    // Codes are for owners, and an unknown payment must be confirmed.
    let new = NewCodes { name: "x".to_owned(), count: 1, rupiah: 50_000, expires_at: None };
    assert!(shop.pay.create_codes(new, &rina.visit, rina.step_up(), new_form()).await.is_err());
    let lost = "TU-20261220-7K3QF9";
    shop.tills.tripay.add(lost, 250_000, PayState::Paid);
    shop.notify(shop.tills.tripay.callback(lost), "tripay").await;
    shop.tills.tripay.set(lost, PayState::Failed);
    let id = shop.pay.unknown_payments(&rina.visit).await.unwrap().remove(0).id;
    assert!(shop.pay.assign_unknown(&id, budi.id, WHY, &rina.visit, new_form()).await.is_err());
    assert_eq!(shop.balance(&budi).await, 0);
    // Switched off a moment ago.
    shop.sql("UPDATE operators SET state = 'off' WHERE name = 'ayu'").await;
    let gone = shop.pay.decide(next, Decision::Whole, WHY, &ayu.visit, Some(ayu.step_up()), new_form()).await;
    assert!(gone.is_err());
}

#[tokio::test]
async fn payments_13_only_a_difference_to_what_was_added_by_hand_is_worth_an_alert() {
    let shop = Shop::new().await;
    let budi = shop.customer("budi").await;
    let rina = shop.operator("rina", Role::Staff).await;
    let link = async |rupiah: i64| {
        shop.credit(budi.user, Micros::rupiah(rupiah)).await;
        let row: i64 = shop.one("SELECT max(id) FROM ledger").await;
        let id = expired(&shop, &budi).await;
        shop.pay.decide(id, Decision::Close { linked: Some(row) }, WHY, &rina.visit, None, new_form()).await.unwrap();
        shop.told().await;
        shop.paid(id).await;
        shop.paid(id).await;
        id
    };
    let same = link(100_000).await;
    assert_eq!((shop.text(same, "alert").await.as_str(), shop.told().await.len()), ("", 0));
    let last = shop.pay.file(same, &rina.visit).await.unwrap().events.pop().unwrap();
    assert!(last.note.starts_with("The payment arrived. Its credit had been added by hand before"), "{}", last.note);
    let less = link(60_000).await;
    let alert = shop.text(less, "alert").await;
    assert!(alert.starts_with("Rp 100.000 arrived for this payment, and Rp 60.000 had been added by hand"), "{alert}");
    assert_eq!(shop.told().await, ["order_alert"]);
    let again = shop.pay.decide(less, Decision::Whole, WHY, &rina.visit, Some(rina.step_up()), new_form()).await;
    assert_eq!(code(again), Code::AlreadyAddedByHand);
}
