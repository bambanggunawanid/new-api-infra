//! Crypto: who may use it, and what happens when not exactly the invoice arrives.

use blance_pay::{CRYPTO_NOTICE, NewOrder, Visitor};
use blance_shapes::Code;
use blance_store::names::PayMethod;
use blance_testkit::Fault;
use blance_testkit::pay::{Operation, PayState};
use serde_json::json;

use crate::common::{HOUR, MINUTE, Shop, code, crypto, from};

// PAR-238, PAR-240
#[tokio::test]
async fn par_238_240_the_country_decides_at_the_page_and_again_at_the_order() {
    let shop = Shop::new().await;
    let budi = shop.customer("budi").await;
    // `XX` and `T1` are what the edge says for "unknown" and Tor.
    for (country, allowed) in [("SG", true), ("DE", true), ("ID", false), ("XX", false), ("T1", false), ("", false)] {
        let network = from(country);
        let options = shop.pay.options(&Visitor { network: &network, customer: None }).await.unwrap();
        assert_eq!(options.method(PayMethod::Crypto).is_some(), allowed, "{country}: the page");
        assert!(options.method(PayMethod::Bank).is_some());
        let result = shop.pay.start(&budi.customer, crypto(50_000), &network).await;
        if allowed {
            shop.pay.cancel(&budi.customer, result.unwrap().id).await.unwrap();
        } else {
            assert_eq!(code(result), Code::CryptoNotAllowed, "{country}: the order");
        }
    }
    let trusting =
        shop.second_with(&[("CRYPTO_ALLOW_UNKNOWN_COUNTRY", "true"), ("CRYPTO_BLOCK_COUNTRIES", "ID,SG")]).await;
    assert!(trusting.pay.start(&budi.customer, crypto(50_000), &from("XX")).await.is_ok());
    assert_eq!(code(trusting.pay.start(&budi.customer, crypto(50_000), &from("SG")).await), Code::CryptoNotAllowed);
}

#[tokio::test]
async fn par_239_the_notice_must_be_accepted_and_its_version_is_kept() {
    let shop = Shop::new().await;
    let budi = shop.customer("budi").await;
    let unread = NewOrder { accepts_notice: false, ..crypto(50_000) };
    assert_eq!(code(shop.pay.start(&budi.customer, unread, &from("SG")).await), Code::CryptoNoticeRequired);
    assert_eq!(code(shop.pay.start(&budi.customer, crypto(49_999), &from("SG")).await), Code::AmountTooLow, "PAR-197");
    shop.set("crypto.notice_version", serde_json::json!("7")).await;
    let id = shop.waiting_crypto(&budi).await;
    assert_eq!(shop.text(id, "notice_version || country").await, "7SG");
    assert!(CRYPTO_NOTICE.starts_with("Crypto payments are handled by OxaPay") && !CRYPTO_NOTICE.contains("  "));
}

#[tokio::test]
async fn par_237_switched_off_means_not_offered() {
    let shop = Shop::with(&[("CRYPTO_ENABLED", "false")]).await;
    let budi = shop.customer("budi").await;
    assert_eq!(code(shop.pay.start(&budi.customer, crypto(50_000), &from("SG")).await), Code::MethodUnavailable);
    assert_eq!(code(shop.pay.start(&budi.customer, crypto(50_000), &from("ID")).await), Code::MethodUnavailable);
}

#[tokio::test]
async fn par_227_one_percent_is_forgiven_and_more_goes_to_an_operator() {
    let shop = Shop::new().await;
    let budi = shop.customer("budi").await;
    let mut credit = 0;
    for (received, state, reason, arrived) in [
        (10_000, "credited", "", 100_000),
        (9_950, "credited", "", 99_500),
        (10_050, "credited", "", 100_500),
        (9_800, "needs_review", "underpaid", 98_000),
        (10_500, "needs_review", "overpaid", 105_000),
    ] {
        let id = shop.waiting_crypto(&budi).await;
        shop.tills.oxapay.receives(id.as_str(), received);
        shop.tills.oxapay.pay(id.as_str());
        shop.notify(shop.tills.oxapay.callback(id.as_str()), "oxapay").await;
        assert_eq!(
            (shop.state(id).await.as_str(), shop.text(id, "review_reason").await.as_str()),
            (state, reason),
            "{received}"
        );
        credit += if state == "credited" { 100_000 } else { 0 };
        assert_eq!(shop.balance(&budi).await, credit, "the whole order or nothing");
        let order = shop.pay.view(&budi.customer, id, false).await.unwrap();
        // The invoice in dollars has four places, so the share is not perfectly round.
        assert!((order.arrived().unwrap() - arrived).abs() <= 10, "{received}: {:?}", order.received);
    }
    shop.is_sound().await;
}

#[tokio::test]
async fn par_227_a_part_waits_until_the_deadline_and_then_for_an_operator() {
    let shop = Shop::new().await;
    let budi = shop.customer("budi").await;
    let id = shop.waiting_crypto(&budi).await;
    shop.tills.oxapay.receives(id.as_str(), 9_000);
    shop.tills.oxapay.set(id.as_str(), PayState::Underpaid);
    shop.notify(shop.tills.oxapay.callback(id.as_str()), "oxapay").await;
    assert_eq!(shop.state(id).await, "pending", "the rest may still come");
    shop.later(66 * MINUTE);
    shop.pay.poll_due().await;
    assert_eq!(
        (shop.state(id).await.as_str(), shop.text(id, "review_reason").await.as_str()),
        ("needs_review", "underpaid")
    );

    let id = shop.waiting_crypto(&budi).await;
    shop.tills.oxapay.set(id.as_str(), PayState::ManuallyAccepted);
    shop.notify(shop.tills.oxapay.callback(id.as_str()), "oxapay").await;
    assert_eq!(
        (shop.state(id).await.as_str(), shop.text(id, "review_reason").await.as_str()),
        ("needs_review", "manual_accept")
    );
    assert_eq!(shop.balance(&budi).await, 0);
}

#[tokio::test]
async fn par_217_another_currency_is_never_credited() {
    let shop = Shop::new().await;
    let budi = shop.customer("budi").await;
    let id = shop.waiting_crypto(&budi).await;
    shop.tills.oxapay.pay(id.as_str());
    shop.tills.oxapay.reads_as(id.as_str(), |data| data["currency"] = "USD".into());
    let callback = shop.tills.oxapay.callback(id.as_str()).currency("USD");
    assert_eq!(shop.notify(callback, "oxapay").await.body, "ok");
    assert_eq!(
        (shop.state(id).await.as_str(), shop.text(id, "review_reason").await.as_str()),
        ("needs_review", "currency_mismatch")
    );
    let order = shop.pay.view(&budi.customer, id, false).await.unwrap();
    assert_eq!(order.arrived(), None, "a share of rupiah would not be true");
}

#[tokio::test]
async fn par_230_a_switched_off_provider_finishes_its_open_orders() {
    let shop = Shop::new().await;
    let budi = shop.customer("budi").await;
    let (coin, bank) = (shop.waiting_crypto(&budi).await, shop.waiting(&budi).await);
    // The next server sells only by Duitku; the keys of the others are still there.
    let next = shop.second_with(&[("CRYPTO_ENABLED", "false"), ("PAY_PROVIDER", "duitku")]).await;
    next.tills.oxapay.pay(coin.as_str());
    next.notify(next.tills.oxapay.callback(coin.as_str()), "oxapay").await;
    next.tills.tripay.pay(bank.as_str());
    next.later(3 * MINUTE);
    assert_eq!(next.pay.poll_due().await.credited, 1);
    assert_eq!(next.balance(&budi).await, 200_000);

    // Without its keys an order can only run out. It is not a fault of the provider.
    let third = shop.waiting(&budi).await;
    let bare = shop
        .second_with(&[
            ("PAY_PROVIDER", "duitku"),
            ("TRIPAY_MERCHANT_CODE", ""),
            ("TRIPAY_API_KEY", ""),
            ("TRIPAY_PRIVATE_KEY", ""),
        ])
        .await;
    bare.later(2 * HOUR);
    let report = bare.pay.poll_due().await;
    assert_eq!((report.expired, report.error), (1, None));
    assert_eq!(bare.state(third).await, "expired");
}

#[tokio::test]
async fn par_227_a_part_that_arrived_goes_to_an_operator_also_when_the_provider_then_says_expired() {
    let shop = Shop::new().await;
    let budi = shop.customer("budi").await;
    let id = shop.waiting_crypto(&budi).await;
    let name = id.as_str();
    shop.tills.oxapay.receives(name, 5_000);
    shop.tills.oxapay.set(name, PayState::Underpaid);
    shop.notify(shop.tills.oxapay.callback(name), "oxapay").await;
    shop.later(61 * MINUTE);
    shop.tills.oxapay.set(name, PayState::Expired);
    shop.notify(shop.tills.oxapay.callback(name), "oxapay").await;
    shop.a_day_of_polls().await;
    let told = shop.told().await;
    assert!(
        shop.state(id).await == "needs_review" || !told.is_empty(),
        "state {}, received {}, told {told:?}",
        shop.state(id).await,
        shop.text(id, "received").await
    );
}

#[tokio::test]
async fn par_227_crypto_without_the_values_is_not_credited_in_full() {
    let shop = Shop::new().await;
    let budi = shop.customer("budi").await;
    let id = shop.waiting_crypto(&budi).await;
    shop.tills.oxapay.receives(id.as_str(), 1_000);
    shop.tills.oxapay.pay(id.as_str());
    shop.tills.oxapay.reads_as(id.as_str(), |data| {
        data["value"] = json!(null);
        data["txs"][0]["value"] = json!(null);
        data["txs"][0]["currency"] = "TRX".into();
    });
    shop.notify(shop.tills.oxapay.callback(id.as_str()), "oxapay").await;
    assert_eq!(
        (shop.state(id).await.as_str(), shop.balance(&budi).await),
        ("needs_review", 0),
        "a tenth arrived, in TRX: {}",
        shop.text(id, "received").await
    );
}

#[tokio::test]
async fn par_227_a_part_goes_to_an_operator_also_when_the_provider_is_silent_at_the_end() {
    let shop = Shop::new().await;
    let budi = shop.customer("budi").await;
    let id = shop.waiting_crypto(&budi).await;
    shop.tills.oxapay.receives(id.as_str(), 5_000);
    shop.tills.oxapay.set(id.as_str(), PayState::Underpaid);
    shop.notify(shop.tills.oxapay.callback(id.as_str()), "oxapay").await;
    shop.tills.oxapay.always(Operation::Read, Fault::Close);
    shop.later(66 * MINUTE);
    assert_eq!(shop.pay.poll_due().await.review, 1);
    assert_eq!(shop.text(id, "review_reason").await, "underpaid");
}

#[tokio::test]
async fn par_227_only_the_two_agreed_coins_are_credited() {
    let shop = Shop::new().await;
    let budi = shop.customer("budi").await;
    for (coin, state) in [("TRX", "needs_review"), ("usdc", "credited")] {
        let id = shop.waiting_crypto(&budi).await;
        shop.tills.oxapay.pay(id.as_str());
        shop.tills.oxapay.reads_as(id.as_str(), move |data| data["txs"][0]["currency"] = coin.into());
        shop.notify(shop.tills.oxapay.callback(id.as_str()), "oxapay").await;
        assert_eq!(shop.state(id).await, state, "{coin}");
        let arrived = shop.pay.view(&budi.customer, id, false).await.unwrap().arrived();
        assert_eq!(arrived.is_some(), coin == "usdc", "nobody says what other coins are worth");
        let reason = if coin == "TRX" { "other_coin" } else { "" };
        assert_eq!(shop.text(id, "review_reason").await, reason);
    }
}
