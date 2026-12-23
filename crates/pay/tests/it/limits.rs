//! PAR-198 to PAR-201, also against orders that are sent at the same moment.

use std::time::Duration;

use blance_pay::PayError;
use blance_shapes::Code;
use blance_testkit::Fault;
use blance_testkit::pay::Operation;
use futures_util::future::join_all;
use serde_json::json;

use crate::common::{HOUR, MINUTE, Shop, bank, code, indonesia};

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn par_199_three_unpaid_orders_also_when_sixteen_are_sent_at_once_to_two_servers() {
    let shop = Shop::new().await;
    let other = shop.second().await;
    let budi = shop.customer("budi").await;
    let network = indonesia();
    let starts = (0..16).map(|n| {
        let pay = if n % 2 == 0 { &shop.pay } else { &other.pay };
        pay.start(&budi.customer, bank(50_000), &network)
    });
    let results = join_all(starts).await;
    let (good, bad): (Vec<_>, Vec<_>) = results.into_iter().partition(Result::is_ok);
    assert_eq!(good.len(), 3);
    assert!(bad.into_iter().all(|r| code(r) == Code::TooManyOpenOrders));
    assert_eq!(shop.tills.tripay.deals().len(), 3, "what was refused never reached the provider");

    let sari = shop.customer("sari").await;
    assert!(shop.start(&sari, bank(50_000)).await.is_ok(), "the limit is each customer's own");
    shop.later(61 * MINUTE);
    assert!(shop.start(&budi, bank(50_000)).await.is_ok(), "what has run out does not count any more");
}

#[tokio::test]
async fn par_198_the_daily_amount_counts_what_can_still_become_credit() {
    let shop = Shop::new().await;
    shop.set("pay.daily_idr", json!(5_000_000)).await;
    shop.set("pay.open_orders", json!(50)).await;
    let budi = shop.customer("budi").await;
    let left = async |shop: &Shop| match shop.start(&budi, bank(5_000_000)).await {
        Err(PayError::DailyLimit { left, .. }) => left,
        other => panic!("{other:?}"),
    };
    let credited = shop.start(&budi, bank(1_000_000)).await.unwrap().id;
    shop.paid(credited).await;
    let cancelled = shop.start(&budi, bank(1_000_000)).await.unwrap().id;
    shop.pay.cancel(&budi.customer, cancelled).await.unwrap();
    let waiting = shop.start(&budi, bank(1_000_000)).await.unwrap().id;
    assert_eq!(left(&shop).await, 2_000_000, "the cancelled page can still be paid");
    // One that never reached the provider cannot be paid.
    shop.tills.tripay.fault(Operation::Create, Fault::Status(500, String::new()));
    assert_eq!(code(shop.start(&budi, bank(1_000_000)).await), Code::PaymentUnavailable);
    assert_eq!(left(&shop).await, 2_000_000);

    shop.later(74 * MINUTE);
    shop.pay.poll_due().await;
    assert_eq!(shop.state(waiting).await, "expired");
    assert_eq!(left(&shop).await, 2_000_000, "until a quarter of an hour after its end");
    shop.later(2 * MINUTE);
    assert_eq!(left(&shop).await, 4_000_000, "then only the credit counts");
    let network = indonesia();
    let visitor = blance_pay::Visitor { network: &network, customer: Some(&budi.customer) };
    let options = shop.pay.options(&visitor).await.unwrap();
    assert_eq!((options.daily, options.left, options.open), (5_000_000, Some(4_000_000), 0));
    shop.later(23 * HOUR);
    assert!(shop.start(&budi, bank(5_000_000)).await.is_ok(), "24 hours, not a calendar day");
}

#[tokio::test]
async fn par_201_ten_orders_in_ten_minutes_and_refusals_do_not_count() {
    let shop = Shop::new().await;
    let budi = shop.customer("budi").await;
    for _ in 0..12 {
        assert_eq!(code(shop.start(&budi, bank(1)).await), Code::AmountTooLow);
    }
    for _ in 0..10 {
        let id = shop.start(&budi, bank(20_000)).await.unwrap().id;
        shop.pay.cancel(&budi.customer, id).await.unwrap();
        shop.later(Duration::from_secs(10));
    }
    let error = shop.start(&budi, bank(20_000)).await.unwrap_err();
    assert_eq!((error.code(), error.wait()), (Code::RateLimited, Some(Duration::from_secs(500))));
    shop.later(Duration::from_secs(501));
    assert!(shop.start(&budi, bank(20_000)).await.is_ok());
}

#[tokio::test]
async fn par_201_forty_attempts_and_a_hundred_and_twenty_looks() {
    let shop = Shop::new().await;
    let budi = shop.customer("budi").await;
    for _ in 0..40 {
        assert_eq!(code(shop.start(&budi, bank(1)).await), Code::AmountTooLow);
    }
    assert_eq!(code(shop.start(&budi, bank(50_000)).await), Code::RateLimited);
    shop.later(10 * MINUTE);
    let id = shop.waiting(&budi).await;
    for _ in 0..120 {
        shop.pay.view(&budi.customer, id, false).await.unwrap();
    }
    assert_eq!(code(shop.pay.view(&budi.customer, id, false).await), Code::RateLimited);
    shop.later(MINUTE);
    assert!(shop.pay.view(&budi.customer, id, false).await.is_ok());
}
