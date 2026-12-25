//! Taking credit back.

use blance_accounts::Role;
use blance_common::OrderId;
use blance_money::Micros;
use blance_pay::{Order, PayError};
use blance_shapes::{Code, Notice, OrderState};
use blance_testkit::Staff;
use blance_testkit::pay::PayState;
use futures_util::future::join_all;

use crate::common::{Shop, code, form};

async fn take(shop: &Shop, ayu: &Staff, id: OrderId, amount: i64, seen: i64) -> Result<Order, PayError> {
    let (amount, seen) = (Micros::rupiah(amount), Micros::rupiah(seen));
    shop.pay.reverse(id, amount, seen, "Paid back at the bank", &ayu.visit, ayu.step_up(), &form()).await
}

// PAR-131, PAR-211
#[tokio::test]
async fn e24_parts_add_up_to_the_order_and_never_to_more() {
    let shop = Shop::new().await;
    let budi = shop.customer("budi").await;
    let (ayu, rina) = (shop.operator("ayu", Role::Owner).await, shop.operator("rina", Role::Staff).await);
    let id = shop.waiting(&budi).await;
    assert_eq!(code(take(&shop, &rina, id, 1, 0).await), Code::OwnerRequired, "taking credit is for owners");
    assert_eq!(code(take(&shop, &ayu, id, 1, 0).await), Code::NotReversible, "nothing was credited yet");
    shop.paid(id).await;
    shop.told().await;

    let order = take(&shop, &ayu, id, 40_000, 0).await.unwrap();
    assert_eq!(
        (order.state, order.taken_back, order.left()),
        (OrderState::Reversed, Micros::rupiah(40_000), Micros::rupiah(60_000))
    );
    assert_eq!(code(take(&shop, &ayu, id, 40_000, 0).await), Code::OrderChanged, "a second operator saw an old page");
    assert_eq!(
        take(&shop, &ayu, id, 60_001, 40_000).await.unwrap_err(),
        PayError::TooMuchToTake(Micros::rupiah(60_000))
    );
    assert_eq!(code(take(&shop, &ayu, id, 0, 40_000).await), Code::AmountInvalid);
    take(&shop, &ayu, id, 60_000, 40_000).await.unwrap();
    assert_eq!(code(take(&shop, &ayu, id, 1, 100_000).await), Code::NotReversible, "all of it is gone");
    assert_eq!(shop.balance(&budi).await, 0);
    let refs: String = shop.one("SELECT group_concat(ref, ' ') FROM ledger WHERE kind = 'reversal'").await;
    assert_eq!(refs, format!("{id}/1 {id}/2"));
    let notices = shop.notices().await;
    assert_eq!(notices.len(), 2);
    let Notice::CreditTakenBack { reason, .. } = &notices[0] else { panic!("{notices:?}") };
    assert!(!reason.contains("bank"), "the operator's note stays with the operators: {reason}");
    shop.is_sound().await;
}

#[tokio::test]
async fn e24_what_running_requests_hold_stays_and_less_is_taken() {
    let shop = Shop::new().await;
    let budi = shop.customer("budi").await;
    let ayu = shop.operator("ayu", Role::Owner).await;
    let provider = shop.provider("maker", "https://api.example.com", "test-provider-key-0001").await;
    let model = shop.model("m-1", provider).await;
    let id = shop.waiting(&budi).await;
    shop.paid(id).await;
    let key = shop.key_with(&budi, |new| new.cap = Micros::rupiah(500_000)).await;
    shop.request(&key, &model, 30_000).await;
    shop.hold(&key, &model, 50_000).await;
    let order = take(&shop, &ayu, id, 100_000, 0).await.unwrap();
    assert_eq!(order.taken_back, Micros::rupiah(20_000), "spent 30.000, held 50.000");
    assert_eq!(shop.balance(&budi).await, 50_000);
    assert_eq!(code(take(&shop, &ayu, id, 80_000, 20_000).await), Code::NothingToReverse);
    shop.is_sound().await;
}

#[tokio::test]
async fn payments_5_a_double_click_and_two_operators_take_once() {
    let shop = Shop::new().await;
    let budi = shop.customer("budi").await;
    let (ayu, rina) = (shop.operator("ayu", Role::Owner).await, shop.operator("rina", Role::Owner).await);
    let id = shop.waiting(&budi).await;
    shop.paid(id).await;
    let (part, none) = (Micros::rupiah(30_000), Micros::ZERO);
    let click = || shop.pay.reverse(id, part, none, "Paid back", &ayu.visit, ayu.step_up(), "one-form");
    let results = join_all((0..8).map(|_| click())).await;
    assert!(results.into_iter().all(|r| r.unwrap().taken_back == part));
    assert_eq!(code(take(&shop, &rina, id, 30_000, 0).await), Code::OrderChanged);
    let foreign = shop.pay.reverse(id, part, part, "Paid back", &rina.visit, ayu.step_up(), "f").await;
    assert_eq!(code(foreign), Code::StepUpRequired);
    assert_eq!(shop.balance(&budi).await, 70_000);
    let amounts: String =
        shop.one("SELECT group_concat(amount, ' ') FROM audit_log WHERE action = 'order.reversed'").await;
    assert_eq!(amounts, "-30000000000");
    shop.is_sound().await;
}

#[tokio::test]
async fn par_221_taking_back_answers_the_alert_about_a_refund() {
    let shop = Shop::new().await;
    let budi = shop.customer("budi").await;
    let ayu = shop.operator("ayu", Role::Owner).await;
    let id = shop.waiting(&budi).await;
    shop.paid(id).await;
    shop.tills.tripay.set(id.as_str(), PayState::Refunded);
    let tell = async || shop.notify(shop.tills.tripay.callback(id.as_str()), "tripay").await;
    tell().await;
    assert!(!shop.text(id, "alert").await.is_empty());
    let order = take(&shop, &ayu, id, 100_000, 0).await.unwrap();
    assert_eq!((order.left(), order.alert), (Micros::ZERO, None));
    tell().await;
    assert_eq!(shop.text(id, "alert").await, "");
}
