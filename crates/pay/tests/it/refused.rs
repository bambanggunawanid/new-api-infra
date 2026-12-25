//! Callbacks and answers that somebody changed, and those that are not about a payment of ours: nothing adds credit.

use blance_testkit::Fault;
use blance_testkit::pay::{Operation, PayState};
use serde_json::json;

use crate::common::Shop;

#[tokio::test]
async fn e22_nothing_wrong_adds_credit_and_everybody_gets_the_right_answer() {
    let shop = Shop::new().await;
    let budi = shop.customer("budi").await;
    let id = shop.waiting(&budi).await;
    let till = &shop.tills.tripay;
    let paid = till.callback(id.as_str()).state(PayState::Paid);
    let refused = r#"{"success":false,"message":"Invalid signature"}"#;
    let not_ours = r#"{"success":false,"message":"Unknown transaction"}"#;
    for (name, callback, body) in [
        ("forged", paid.clone().forged(), refused),
        ("unsigned", paid.clone().unsigned(), refused),
        ("altered", paid.clone().altered_after_signing(), refused),
        ("another event", paid.clone().event("other"), not_ours),
        ("not a closed payment", paid.clone().change(|b| b["is_closed_payment"] = 0.into()), not_ours),
        ("another reference", paid.clone().reference("T-OTHER"), not_ours),
        ("unknown order", paid.clone().order("TU-20261223-222222"), not_ours),
        ("no order number", paid.clone().order("hello"), not_ours),
        // The provider itself says "not paid": the callback alone is worth nothing.
        ("signed but not true", paid.clone(), r#"{"success":true}"#),
        ("signed with another amount", paid.clone().amount(1), r#"{"success":true}"#),
    ] {
        let reply = shop.notify(callback, "tripay").await;
        assert_eq!((reply.status, reply.body.as_str()), (200, body), "{name}");
        assert_eq!((shop.state(id).await.as_str(), shop.balance(&budi).await), ("pending", 0), "{name}");
    }
    shop.is_sound().await;
}

#[tokio::test]
async fn e22_duitku_and_oxapay_refuse_in_their_own_words() {
    let shop = Shop::with(&[("PAY_PROVIDER", "duitku")]).await;
    let budi = shop.customer("budi").await;
    let id = shop.waiting(&budi).await;
    let till = &shop.tills.duitku;
    let paid = till.callback(id.as_str()).state(PayState::Paid);
    for (callback, status) in [
        (paid.clone().forged(), 401),
        (paid.clone().signed_with_md5(), 401),
        (paid.clone().signature_version(2), 401),
        (paid.clone().change(|b| b["merchantCode"] = "DS2".into()), 401),
        (paid.clone().order("TU-20261223-222222"), 200),
    ] {
        assert_eq!(shop.notify(callback.clone(), "duitku").await.status, status, "{callback:?}");
    }
    till.pay(id.as_str());
    till.fault(Operation::Read, Fault::Status(500, String::new()));
    assert_eq!(shop.notify(till.callback(id.as_str()), "duitku").await.status, 503, "please send it again");
    assert_eq!(shop.balance(&budi).await, 0);
    let reply = shop.notify(till.callback(id.as_str()), "duitku").await;
    assert_eq!((reply.status, reply.body.as_str(), shop.balance(&budi).await), (200, "OK", 100_000));

    let coin = shop.waiting_crypto(&budi).await;
    let till = &shop.tills.oxapay;
    till.pay(coin.as_str());
    assert_eq!(shop.notify(till.callback(coin.as_str()).forged(), "oxapay").await.status, 400);
    let payout = till.callback(coin.as_str()).change(|b| b["type"] = "payout".into());
    assert_eq!(shop.notify(payout, "oxapay").await.body, "ok");
    assert_eq!(shop.state(coin).await, "pending");
    till.fault(Operation::Read, Fault::Close);
    assert_eq!(shop.notify(till.callback(coin.as_str()), "oxapay").await.status, 500);
    assert_eq!(shop.notify(till.callback(coin.as_str()), "oxapay").await.body, "ok");
    assert_eq!(shop.balance(&budi).await, 200_000);
    shop.is_sound().await;
}

// PAR-228
#[tokio::test]
async fn e22_only_the_three_addresses_exist_and_only_for_connected_providers() {
    let shop = Shop::with(&[("OXAPAY_MERCHANT_KEY", ""), ("CRYPTO_ENABLED", "")]).await;
    let client = blance_testkit::plain_client();
    let post =
        async |path: &str, body: Vec<u8>| client.post(shop.webhook(path)).body(body).send().await.unwrap().status();
    assert_eq!(post("oxapay", Vec::new()).await, 404);
    assert_eq!(post("paypal", Vec::new()).await, 404);
    assert_eq!(post("tripay", vec![b'x'; 65 * 1024]).await, 413);
    assert_eq!(client.get(shop.webhook("tripay")).send().await.unwrap().status(), 405);
}

/// PAR-343
#[tokio::test]
async fn par_215_no_changed_callback_and_no_changed_answer_adds_credit() {
    let shop = Shop::new().await;
    let budi = shop.customer("budi").await;
    let id = shop.waiting(&budi).await;
    let (headers, body) = shop.tills.tripay.callback(id.as_str()).state(PayState::Paid).message();
    let http = reqwest::Client::builder().no_proxy().build().unwrap();
    let post =
        |headers: http::HeaderMap, body: Vec<u8>| http.post(shop.webhook("tripay")).headers(headers).body(body).send();
    shop.tills.tripay.pay(id.as_str());
    let mut refused = 0;
    // Every single byte changed, and every length cut off.
    for at in 0..body.len() {
        let mut changed = body.to_vec();
        changed[at] ^= 1;
        for bytes in [changed, body[..at].to_vec()] {
            let answer = post(headers.clone(), bytes).await.unwrap().text().await.unwrap();
            refused += u32::from(answer.contains("Invalid signature"));
        }
    }
    assert_eq!(refused as usize, 2 * body.len());
    let mut long = body.to_vec();
    long.resize(64 * 1024 + 1, b' ');
    assert_eq!(post(headers.clone(), long).await.unwrap().status(), 413);
    assert_eq!((shop.balance(&budi).await, shop.count("order_payloads").await), (0, 1), "only the creation is kept");
    // The provider's own answer: anything that is not exactly the amount.
    for amount in [
        json!(99_999),
        json!(100_001),
        json!("100000.01"),
        json!(true),
        json!(null),
        json!([100_000]),
        json!({"a": 100_000}),
        json!(-100_000),
        json!(0),
        json!("0x186A0"),
        json!("100.000"),
        json!("100,000"),
    ] {
        let order = shop.order_with(&budi, |new| (new.rupiah, new.provider_ref) = (100_000, None)).await;
        shop.tills.tripay.add(order.as_str(), 100_000, PayState::Paid);
        let said = amount.clone();
        shop.tills.tripay.reads_as(order.as_str(), move |data| data["amount"] = said.clone());
        shop.notify(shop.tills.tripay.callback(order.as_str()), "tripay").await;
        assert_eq!(shop.state(order).await, "needs_review", "{amount}");
    }
    assert_eq!(shop.balance(&budi).await, 0);
    // The message of one order with the reference of another, both ways.
    let other = shop.order_with(&budi, |new| new.rupiah = 100_000).await;
    let mixed = shop.tills.tripay.callback(id.as_str()).order(other.as_str());
    shop.notify(mixed, "tripay").await;
    assert_eq!((shop.state(other).await.as_str(), shop.balance(&budi).await), ("pending", 0));
    // Odd numbers.
    for odd in [
        "",
        " ",
        "TU-20261223-7K3QF9' OR 1=1 --",
        "tu-20261223-7k3qf9",
        "TU-20261223-7K3QF9\0",
        "\u{202e}TU",
        "TU-20261223-7K3QFI",
        &"9".repeat(5_000),
    ] {
        let reply = shop.notify(shop.tills.tripay.callback(id.as_str()).order(odd), "tripay").await;
        assert_eq!(reply.status, 200);
    }
    assert_eq!(shop.balance(&budi).await, 0);
    shop.is_sound().await;
}

#[tokio::test]
async fn par_226_the_versions_of_duitku_cannot_be_exchanged() {
    let shop = Shop::with(&[("PAY_PROVIDER", "duitku"), ("DUITKU_SIGNATURE_VERSION", "2")]).await;
    let budi = shop.customer("budi").await;
    let id = shop.waiting(&budi).await;
    let version = shop.one::<i64>("SELECT signature_version FROM orders").await;
    shop.tills.duitku.pay(id.as_str());
    let old = shop.notify(shop.tills.duitku.callback(id.as_str()).signature_version(1), "duitku").await;
    let md5 = shop.notify(shop.tills.duitku.callback(id.as_str()).signed_with_md5(), "duitku").await;
    assert_eq!((version, old.status, md5.status, shop.balance(&budi).await), (2, 401, 401, 0));
    let right = shop.notify(shop.tills.duitku.callback(id.as_str()).signature_version(2), "duitku").await;
    assert_eq!((right.status, shop.balance(&budi).await), (200, 100_000));
}
