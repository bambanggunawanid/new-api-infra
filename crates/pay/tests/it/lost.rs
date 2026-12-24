//! Answers that get lost at every step: the customer's money is found all the same.

use blance_common::OrderId;
use blance_shapes::Code;
use blance_store::names::PayProvider;
use blance_testkit::pay::{Operation, PayState};
use blance_testkit::{Buyer, Fault};

use crate::common::{HOUR, MINUTE, Shop, bank, code};

/// The provider made the page, but its answer never came.
async fn lost_creation(shop: &Shop, budi: &Buyer) -> OrderId {
    shop.pay.channels(100_000, MINUTE).await.unwrap();
    shop.tills.tripay.fault(Operation::Create, Fault::LoseAnswer);
    shop.tills.duitku.fault(Operation::Create, Fault::LoseAnswer);
    assert_eq!(code(shop.start(budi, bank(100_000)).await), Code::PaymentUnavailable);
    shop.one::<String>("SELECT id FROM orders WHERE state = 'failed'").await.parse().unwrap()
}

#[tokio::test]
async fn payments_11_the_number_of_a_signed_callback_replaces_a_lost_answer() {
    let shop = Shop::new().await;
    let budi = shop.customer("budi").await;
    let id = lost_creation(&shop, &budi).await;
    assert_eq!((shop.state(id).await.as_str(), shop.text(id, "provider_ref").await.as_str()), ("failed", ""));
    assert!(shop.text(id, "last_error").await.contains("may have made a payment page"));
    // A forged callback cannot plant a number.
    let forged = shop.tills.tripay.callback(id.as_str()).state(PayState::Paid).forged();
    shop.notify(forged, "tripay").await;
    shop.paid(id).await;
    let reference = shop.tills.tripay.deal(id.as_str()).reference;
    assert_eq!((shop.state(id).await.as_str(), shop.balance(&budi).await), ("credited", 100_000));
    assert_eq!(shop.text(id, "provider_ref").await, reference);
    shop.is_sound().await;
}

#[tokio::test]
async fn duitku_knows_our_number_so_the_job_finds_a_lost_page() {
    let shop = Shop::with(&[("PAY_PROVIDER", "duitku")]).await;
    let budi = shop.customer("budi").await;
    let id = lost_creation(&shop, &budi).await;
    shop.tills.duitku.pay(id.as_str());
    shop.later(HOUR);
    assert_eq!(shop.pay.poll_due().await.credited, 1);
    assert_eq!(shop.text(id, "provider_ref").await, shop.tills.duitku.deal(id.as_str()).reference);
    assert_eq!(shop.balance(&budi).await, 100_000);
}

#[tokio::test]
async fn a_number_that_belongs_to_another_order_is_not_taken_from_an_answer() {
    let shop = Shop::with(&[("PAY_PROVIDER", "duitku")]).await;
    let budi = shop.customer("budi").await;
    let first = shop.waiting(&budi).await;
    let second = lost_creation(&shop, &budi).await;
    let taken = shop.text(first, "provider_ref").await;
    shop.tills.duitku.reads_as(second.as_str(), move |data| data["reference"] = taken.clone().into());
    shop.tills.duitku.pay(second.as_str());
    shop.later(HOUR);
    shop.pay.poll_due().await;
    let review = shop.text(second, "review_reason").await;
    assert_eq!((shop.state(second).await.as_str(), review.as_str()), ("needs_review", "duplicate_reference"));
    assert_eq!(shop.balance(&budi).await, 0);
    shop.is_sound().await;
}

#[tokio::test]
async fn every_lost_answer_to_a_question_is_asked_again() {
    for fault in [
        Fault::Close,
        Fault::LoseAnswer,
        Fault::CutShort,
        Fault::Page,
        Fault::Status(500, String::new()),
        Fault::Redirect("http://127.0.0.1/".to_owned()),
    ] {
        let shop = Shop::new().await;
        let budi = shop.customer("budi").await;
        let id = shop.waiting(&budi).await;
        shop.tills.tripay.fault(Operation::Read, fault.clone());
        assert_eq!(shop.paid(id).await.body, r#"{"success":false,"message":"Try again later"}"#, "{fault:?}");
        assert_eq!((shop.state(id).await.as_str(), shop.balance(&budi).await), ("pending", 0));
        assert!(!shop.text(id, "last_error").await.is_empty());
        shop.later(3 * MINUTE);
        assert_eq!(shop.pay.poll_due().await.credited, 1, "{fault:?}");
        shop.is_sound().await;
    }
}

#[tokio::test]
async fn an_answer_of_ours_that_gets_lost_makes_the_provider_repeat_and_nothing_more() {
    let shop = Shop::new().await;
    let budi = shop.customer("budi").await;
    let id = shop.waiting(&budi).await;
    // The provider goes away while we ask.
    let gate = blance_testkit::Gate::new();
    shop.tills.tripay.pay(id.as_str());
    shop.tills.tripay.fault(Operation::Read, Fault::Hold(gate.clone()));
    let first = shop.tills.tripay.callback(id.as_str()).to(&shop.webhook("tripay"));
    let task = tokio::spawn(async move { first.try_send().await });
    gate.reached().await;
    task.abort();
    let _ = task.await;
    gate.open();
    assert_eq!(shop.paid(id).await.body, r#"{"success":true}"#);
    assert_eq!((shop.balance(&budi).await, shop.count("ledger").await), (100_000, 1));
}

/// The provider repeats a message four times, two minutes apart, while it cannot be asked. Then it works again.
async fn told_in_vain(shop: &Shop, id: OrderId) {
    shop.tills
        .tripay
        .always(Operation::Read, Fault::Status(500, r#"{"success":false,"message":"maintenance"}"#.to_owned()));
    for _ in 0..4 {
        let reply = shop.notify(shop.tills.tripay.callback(id.as_str()), "tripay").await;
        assert!(reply.body.contains("Try again later"), "{}", reply.body);
        shop.later(2 * MINUTE);
    }
    shop.tills.tripay.heal();
}

#[tokio::test]
async fn a_signed_paid_for_a_lost_creation_is_asked_about_until_the_provider_answers() {
    let shop = Shop::new().await;
    let budi = shop.customer("budi").await;
    shop.pay.channels(100_000, MINUTE).await.unwrap();
    shop.tills.tripay.fault(Operation::Create, Fault::LoseAnswer);
    assert!(shop.start(&budi, bank(100_000)).await.is_err());
    let id: OrderId = shop.one::<String>("SELECT id FROM orders").await.parse().unwrap();
    shop.tills.tripay.pay(id.as_str());
    told_in_vain(&shop, id).await;
    shop.a_day_of_polls().await;
    let told = shop.told().await;
    assert!(
        shop.balance(&budi).await == 100_000 || told.iter().any(|t| t.contains("order") || t.contains("unknown")),
        "state {}, balance {}, stored messages {}, told {told:?}",
        shop.state(id).await,
        shop.balance(&budi).await,
        shop.count("order_payloads").await
    );
}

#[tokio::test]
async fn a_signed_paid_two_days_late_is_asked_about_until_the_provider_answers() {
    let shop = Shop::new().await;
    let budi = shop.customer("budi").await;
    let id = shop.waiting(&budi).await;
    shop.a_day_of_polls().await;
    shop.a_day_of_polls().await;
    shop.told().await;
    shop.tills.tripay.pay(id.as_str());
    told_in_vain(&shop, id).await;
    shop.a_day_of_polls().await;
    let told = shop.told().await;
    assert!(shop.balance(&budi).await == 100_000 || !told.is_empty(), "{}, told {told:?}", shop.state(id).await);
}

#[tokio::test]
async fn a_signed_refund_after_credit_is_asked_about_until_the_provider_answers() {
    let shop = Shop::new().await;
    let budi = shop.customer("budi").await;
    let id = shop.waiting(&budi).await;
    shop.paid(id).await;
    shop.told().await;
    shop.tills.tripay.set(id.as_str(), PayState::Refunded);
    told_in_vain(&shop, id).await;
    shop.a_day_of_polls().await;
    let told = shop.told().await;
    assert!(told.contains(&"order_alert"), "told {told:?}, alert {:?}", shop.text(id, "alert").await);
}

/// The callback's work ends at each of its waiting points, as when the server is killed there.
#[tokio::test]
async fn a_callback_that_dies_at_any_moment_costs_nobody_anything() {
    let shop = Shop::new().await;
    let budi = shop.customer("budi").await;
    let mut died = 0;
    for polls in 1..14 {
        let id = shop.order_with(&budi, |new| (new.rupiah, new.provider_ref) = (10_000, None)).await;
        let deal = shop.tills.tripay.add(id.as_str(), 10_000, PayState::Paid);
        shop.sql(format!("UPDATE orders SET provider_ref = '{}' WHERE id = '{id}'", deal.reference)).await;
        let (headers, body) = shop.tills.tripay.callback(id.as_str()).message();
        let mut work = Box::pin(shop.pay.callback(PayProvider::Tripay, &headers, body));
        let mut left = polls;
        let done = std::future::poll_fn(|context| {
            left -= 1;
            match work.as_mut().poll(context) {
                std::task::Poll::Ready(_) => std::task::Poll::Ready(true),
                std::task::Poll::Pending if left == 0 => std::task::Poll::Ready(false),
                std::task::Poll::Pending => std::task::Poll::Pending,
            }
        })
        .await;
        drop(work);
        died += u32::from(!done);
        shop.later(3 * MINUTE);
        shop.pay.poll_due().await;
        assert_eq!(shop.state(id).await, "credited", "after {polls} polls");
        assert_eq!(shop.balance(&budi).await, 10_000 * polls);
    }
    assert!(died >= 1);
    shop.is_sound().await;
}

#[tokio::test]
async fn a_signed_message_without_an_answer_for_six_hours_is_told_once_and_the_job_goes_on() {
    let shop = Shop::new().await;
    let budi = shop.customer("budi").await;
    let id = lost_creation(&shop, &budi).await;
    shop.tills.tripay.pay(id.as_str());
    shop.tills.tripay.always(Operation::Read, Fault::Close);
    shop.notify(shop.tills.tripay.callback(id.as_str()), "tripay").await;
    shop.later(5 * HOUR);
    shop.pay.poll_due().await;
    assert_eq!(shop.told().await, Vec::<&str>::new());
    shop.a_day_of_polls().await;
    assert_eq!(shop.told().await, ["order_alert"]);
    assert!(shop.text(id, "alert").await.starts_with("The provider sent a signed message about this payment at 2026-"));
    shop.tills.tripay.heal();
    shop.later(HOUR);
    assert_eq!(shop.pay.poll_due().await.credited, 1);
    assert_eq!((shop.text(id, "alert").await.as_str(), shop.balance(&budi).await), ("", 100_000));
    assert_eq!(shop.text(id, "told_at").await, "", "it is dealt with");
}

#[tokio::test]
async fn a_signed_message_that_names_no_payment_is_told_because_nobody_can_ask() {
    let shop = Shop::new().await;
    let budi = shop.customer("budi").await;
    let id = lost_creation(&shop, &budi).await;
    shop.notify(shop.tills.tripay.callback(id.as_str()).reference(""), "tripay").await;
    shop.a_day_of_polls().await;
    assert_eq!(shop.told().await, ["order_alert"]);
}
