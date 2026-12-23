use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use axum::Router;
use axum::body::Bytes;
use axum::extract::State;
use axum::routing::any;
use blance_testkit::pay::{Operation, PayState, sign};
use blance_testkit::{Fault, MockDuitku, MockOxapay, MockTripay, Server, TestClock, plain_client, serve};
use serde_json::{Value, json};

const ORDER: &str = "TU-20261220-7K3QF9";

fn golden() -> Value {
    serde_json::from_str(include_str!("../fixtures/golden-payments.json")).unwrap()
}

fn text(value: &Value) -> &str {
    value.as_str().unwrap()
}

// Signatures.

#[test]
fn signatures_match_the_golden_vectors() {
    let golden = golden();
    let g = &golden["tripay_request_signature"];
    let made = sign::tripay_request(text(&g["pk"]), text(&g["mc"]), text(&g["ref"]), g["amt"].as_i64().unwrap());
    assert_eq!(made, text(&g["sig"]));
    let g = &golden["tripay_callback_signature"];
    assert_eq!(sign::tripay_callback(text(&g["pk"]), text(&g["body"]).as_bytes()), text(&g["sig"]));
    let g = &golden["duitku_request"];
    for (version, name) in [(1, "v1"), (2, "v2")] {
        let body = text(&g["body"]).as_bytes();
        let made = sign::duitku_request(text(&g["api_key"]), text(&g["merchant"]), text(&g["ts"]), body, version);
        assert_eq!(made, text(&g[name]));
    }
    let g = &golden["duitku_callback"];
    let field = |name: &str| text(&g["fields"][name]).to_owned();
    assert_eq!(sign::duitku_callback(text(&g["api_key"]), field, 1), text(&g["v1"]));
    assert_eq!(sign::duitku_callback(text(&g["api_key"]), field, 2), text(&g["v2"]));
    assert_eq!(sign::duitku_status(text(&g["api_key"]), "DS1", ORDER), text(&g["status_sig"]));
    let g = &golden["oxapay_webhook"];
    assert_eq!(sign::oxapay_callback(text(&g["key"]), text(&g["body"]).as_bytes()), text(&g["hmac_sha512"]));
}

#[test]
fn signatures_match_the_vectors_the_providers_publish() {
    let tripay = sign::tripay_request("ytf6ooi2gmlNPfpchd94jDOk8hRWOu", "T0001", "INV55567", 1_500_000);
    assert_eq!(tripay, "9f167eba844d1fcb369404e2bda53702e2f78f7aa12e91da6715414e65b8c86a");
    let key = "DXXXXCX80TZJ85Q70QCI";
    let status = "b80fd7de2ea8d95da86994ea0ba547bcdcd4451935929ee85ce52f04f3d98fd0";
    assert_eq!(sign::duitku_status(key, "DXXXX", "ORDER123"), status);
    let md5 = sign::duitku_callback_md5(key, "DXXXX", "100000", "TU-20261220-8F3K2Q");
    assert_eq!(md5, "42162605b3e48e8f9688d19bc07357a6");
}

// Our side: keeps the callbacks and answers "ok".

type Received = Arc<std::sync::Mutex<Vec<(String, axum::http::HeaderMap, Bytes)>>>;

async fn shop() -> (Server, Received) {
    let received = Received::default();
    let take = |State(kept): State<Received>, uri: axum::http::Uri, headers: axum::http::HeaderMap, body: Bytes| async move {
        kept.lock().unwrap().push((uri.to_string(), headers, body));
        "ok"
    };
    (serve(Router::new().fallback(any(take)).with_state(received.clone())).await, received)
}

fn tripay_order(tripay: &MockTripay, shop: &Server, order: &str, amount: i64) -> Value {
    json!({
        "method": "QRIS2", "merchant_ref": order, "amount": amount, "customer_name": "rina",
        "customer_email": "rina@example.test",
        "order_items": [{"sku": "CREDIT", "name": "Account credit", "price": amount, "quantity": 1}],
        "callback_url": format!("{}/api/pay/webhook/tripay", shop.url()),
        "return_url": format!("{}/pay/return/?o={order}", shop.url()), "expired_time": 4_000_000_000_i64,
        "signature": sign::tripay_request(tripay.private_key(), tripay.merchant_code(), order, amount),
    })
}

async fn tripay_call(tripay: &MockTripay, path: &str, body: Option<Value>) -> (u16, Value) {
    let url = format!("{}{path}", tripay.base_url());
    let client = plain_client();
    let ask = body.map_or_else(|| client.get(&url), |body| client.post(&url).json(&body));
    let answer = ask.bearer_auth(tripay.api_key()).send().await.unwrap();
    (answer.status().as_u16(), answer.json().await.unwrap())
}

#[tokio::test]
async fn tripay_creates_reads_lists_and_calls_back() {
    let (tripay, (shop, received)) = (MockTripay::start().await, shop().await);
    let (status, made) =
        tripay_call(&tripay, "/transaction/create", Some(tripay_order(&tripay, &shop, ORDER, 100_000))).await;
    let data = &made["data"];
    assert_eq!((status, &made["success"], &data["status"]), (200, &json!(true), &json!("UNPAID")));
    let reference = text(&data["reference"]).to_owned();
    assert!(text(&data["checkout_url"]).ends_with(&format!("/checkout/{reference}")));
    assert_eq!(tripay.deal(ORDER).request["customer_name"], "rina");

    let detail = format!("/transaction/detail?reference={reference}");
    assert_eq!(tripay_call(&tripay, &detail, None).await.1["data"]["status"], "UNPAID");
    tripay.pay(ORDER);
    let (_, read) = tripay_call(&tripay, &detail, None).await;
    assert_eq!((&read["data"]["status"], &read["data"]["amount"]), (&json!("PAID"), &json!(100_000)));

    let reply = tripay.callback(ORDER).send().await;
    assert_eq!((reply.status, reply.body.as_str()), (200, "ok"));
    let (path, headers, body) = received.lock().unwrap()[0].clone();
    assert_eq!(
        (path.as_str(), headers["x-callback-event"].to_str().unwrap()),
        ("/api/pay/webhook/tripay", "payment_status")
    );
    assert_eq!(headers["x-callback-signature"].to_str().unwrap(), sign::tripay_callback(tripay.private_key(), &body));
    let body: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(
        (&body["merchant_ref"], &body["total_amount"], &body["is_closed_payment"], &body["payment_method"]),
        (&json!(ORDER), &json!(100_000), &json!(1), &json!("QRIS"))
    );

    // The list: newest first, in pages, with filters and its own name for the deadline.
    for number in 0..4 {
        tripay.add(&format!("TU-LOST-{number}"), 20_000, PayState::Paid);
    }
    let (_, list) = tripay_call(&tripay, "/merchant/transactions?page=2&per_page=2&sort=asc", None).await;
    let names: Vec<&str> = list["data"].as_array().unwrap().iter().map(|row| text(&row["merchant_ref"])).collect();
    assert_eq!(names, ["TU-LOST-1", "TU-LOST-2"]);
    let page = &list["pagination"];
    assert_eq!((&page["total_records"], &page["last_page"], &page["next_page"]), (&json!(5), &json!(3), &json!(3)));
    assert!(list["data"][0].get("expired_time").is_none() && list["data"][0]["expired_at"].is_i64());
    let one = tripay_call(&tripay, &format!("/merchant/transactions?merchant_ref={ORDER}&status=PAID"), None).await.1;
    assert_eq!(one["data"].as_array().unwrap().len(), 1);
    assert_eq!(tripay_call(&tripay, "/merchant/transactions?per_page=51", None).await.0, 400);
    assert_eq!(tripay.last().query_value("per_page").as_deref(), Some("51"));

    let (_, channels) = tripay_call(&tripay, "/merchant/payment-channel", None).await;
    let codes: Vec<&str> = channels["data"].as_array().unwrap().iter().map(|c| text(&c["code"])).collect();
    assert!(codes.contains(&"QRIS2") && codes.contains(&"ALFAMART"));
    assert!(channels["data"].as_array().unwrap().iter().any(|channel| channel["active"] == false));
}

#[tokio::test]
async fn tripay_refuses_what_the_real_one_refuses() {
    let (tripay, (shop, _)) = (MockTripay::start().await, shop().await);
    let good = tripay_order(&tripay, &shop, ORDER, 100_000);
    let with = |field: &str, value: Value| {
        let mut body = good.clone();
        body[field] = value;
        body
    };
    let resigned = |amount: i64, method: &str| {
        let mut body = tripay_order(&tripay, &shop, ORDER, amount);
        body["method"] = method.into();
        body
    };
    for (body, words) in [
        (with("signature", json!("0".repeat(64))), "Invalid signature"),
        (with("amount", json!(100_001)), "Invalid signature"),
        (with("amount", json!("100000")), "amount"),
        (with("customer_email", json!("")), "customer_email"),
        (with("order_items", json!([])), "items does not match"),
        (with("expired_time", json!(1)), "in the past"),
        (resigned(100_000, "VISA"), "not enabled"),
        (resigned(999, "QRIS2"), "limits"),
        (resigned(100_000, "OVO"), "customer_phone"),
    ] {
        let (status, answer) = tripay_call(&tripay, "/transaction/create", Some(body)).await;
        assert!(status == 400 && answer["success"] == false && text(&answer["message"]).contains(words), "{answer}");
    }
    assert!(tripay.deals().is_empty());
    assert_eq!(tripay_call(&tripay, "/transaction/create", Some(good.clone())).await.0, 200);
    assert_eq!(tripay_call(&tripay, "/transaction/create", Some(good)).await.1["message"], "Duplicate merchant_ref");
    let url = format!("{}/merchant/payment-channel", tripay.base_url());
    let without: Value = plain_client().get(&url).send().await.unwrap().json().await.unwrap();
    assert!(text(&without["message"]).starts_with("Undefined Authorization token"));
    let wrong: Value = plain_client().get(&url).bearer_auth("x").send().await.unwrap().json().await.unwrap();
    assert_eq!(wrong["message"], "Invalid API Key");
}

fn duitku_order(shop: &Server, order: &str, amount: i64) -> Value {
    json!({
        "paymentAmount": amount, "merchantOrderId": order, "productDetails": "Account credit",
        "email": "rina@example.test", "customerVaName": "rina", "expiryPeriod": 60,
        "itemDetails": [{"name": "Account credit", "price": amount, "quantity": 1}],
        "callbackUrl": format!("{}/api/pay/webhook/duitku", shop.url()), "returnUrl": format!("{}/pay/return/", shop.url()),
    })
}

async fn duitku_create(duitku: &MockDuitku, body: &Value, version: u8, time: i64) -> (u16, Value) {
    let (bytes, time) = (body.to_string(), time.to_string());
    let signature = sign::duitku_request(duitku.api_key(), duitku.merchant_code(), &time, bytes.as_bytes(), version);
    let answer = plain_client()
        .post(format!("{}/api/merchant/createInvoice", duitku.base_url()))
        .header("content-type", "application/json")
        .header("x-duitku-merchantcode", duitku.merchant_code())
        .header("x-duitku-timestamp", time)
        .header("x-duitku-signature", signature)
        .header("x-duitku-signature-version", version.to_string())
        .body(bytes)
        .send()
        .await
        .unwrap();
    (answer.status().as_u16(), answer.json().await.unwrap())
}

async fn duitku_status(duitku: &MockDuitku, order: &str, signature: &str) -> (u16, Value) {
    let ask = json!({"merchantCode": duitku.merchant_code(), "merchantOrderId": order, "signature": signature});
    let url = format!("{}/api/merchant/transactionStatus", duitku.base_url());
    let answer = plain_client().post(url).json(&ask).send().await.unwrap();
    (answer.status().as_u16(), answer.json().await.unwrap())
}

#[tokio::test]
async fn duitku_works_with_both_signatures_and_checks_the_time() {
    let (duitku, (shop, received)) = (MockDuitku::start().await, shop().await);
    let clock = TestClock::default();
    duitku.use_clock(Arc::new(clock.clone()));
    let now = blance_common::Clock::now(&clock).get();
    for (version, order) in [(1, "TU-ONE"), (2, "TU-TWO")] {
        let (status, made) = duitku_create(&duitku, &duitku_order(&shop, order, 100_000), version, now).await;
        assert_eq!((status, &made["statusCode"]), (200, &json!("00")));
        assert_eq!(duitku.deal(order).signature_version, version);
        let signature = sign::duitku_status(duitku.api_key(), duitku.merchant_code(), order);
        assert_eq!(duitku_status(&duitku, order, &signature).await.1["statusCode"], "01");
        duitku.pay(order);
        let read = duitku_status(&duitku, order, &signature).await.1;
        assert_eq!((&read["statusCode"], &read["amount"]), (&json!("00"), &json!("100000")));
        duitku.set(order, PayState::Expired);
        assert_eq!(duitku_status(&duitku, order, &signature).await.1["statusCode"], "02");
        assert_eq!(duitku_status(&duitku, order, "00").await.0, 401);

        duitku.pay(order);
        duitku.callback(order).send().await;
        let (_, headers, body) = received.lock().unwrap().pop().unwrap();
        assert_eq!(headers["content-type"], "application/x-www-form-urlencoded");
        let fields: std::collections::HashMap<String, String> =
            url::form_urlencoded::parse(&body).into_owned().collect();
        let expected = sign::duitku_callback(duitku.api_key(), |name| fields[name].clone(), version);
        assert_eq!((&fields["signature"], fields["resultCode"].as_str()), (&expected, "00"));
    }
    assert_eq!(duitku_create(&duitku, &duitku_order(&shop, "TU-LATE", 100_000), 1, now - 300_001).await.0, 401);
    assert_eq!(duitku_create(&duitku, &duitku_order(&shop, "TU-SMALL", 9_999), 1, now).await.0, 400);
    assert_eq!(duitku_create(&duitku, &duitku_order(&shop, "TU-ONE", 100_000), 1, now).await.0, 409);
    let mut wrong = duitku_order(&shop, "TU-NAME", 100_000);
    wrong["customerVaName"] = "rina_budi".into();
    assert_eq!(duitku_create(&duitku, &wrong, 1, now).await.0, 400);
    wrong = duitku_order(&shop, "TU-ITEMS", 100_000);
    wrong["itemDetails"][0]["price"] = 5.into();
    assert_eq!(duitku_create(&duitku, &wrong, 1, now).await.0, 409);
    assert_eq!(
        duitku_status(&duitku, "TU-NONE", &sign::duitku_status(duitku.api_key(), "DS1", "TU-NONE")).await.0,
        400
    );
}

fn oxapay_order(shop: &Server, order: &str, amount: i64) -> Value {
    json!({
        "amount": amount, "currency": "IDR", "lifetime": 60, "fee_paid_by_payer": 0, "under_paid_coverage": 1,
        "mixed_payment": true, "callback_url": format!("{}/api/pay/webhook/oxapay", shop.url()),
        "return_url": format!("{}/pay/return/?o={order}", shop.url()), "order_id": order,
        "description": "Account credit", "sandbox": true,
    })
}

async fn oxapay_call(oxapay: &MockOxapay, path: &str, body: Option<Value>) -> (u16, Value) {
    let url = format!("{}{path}", oxapay.base_url());
    let client = plain_client();
    let ask = body.map_or_else(|| client.get(&url), |body| client.post(&url).json(&body));
    let answer = ask.header("merchant_api_key", oxapay.merchant_key()).send().await.unwrap();
    (answer.status().as_u16(), answer.json().await.unwrap())
}

#[tokio::test]
async fn oxapay_creates_reads_lists_and_calls_back() {
    let (oxapay, (shop, received)) = (MockOxapay::start().await, shop().await);
    let (status, made) = oxapay_call(&oxapay, "/payment/invoice", Some(oxapay_order(&shop, ORDER, 100_000))).await;
    assert_eq!((status, &made["status"]), (200, &json!(200)));
    let read = format!("/payment/{}", text(&made["data"]["track_id"]));
    assert_eq!(oxapay_call(&oxapay, &read, None).await.1["data"]["status"], "waiting");
    oxapay.pay(ORDER);
    let data = oxapay_call(&oxapay, &read, None).await.1["data"].clone();
    assert_eq!(
        (&data["status"], &data["value"], &data["sent_value"]),
        (&json!("paid"), &json!(5.4271), &json!(5.4271))
    );
    oxapay.receives(ORDER, 9_000);
    oxapay.set(ORDER, PayState::Underpaid);
    let data = oxapay_call(&oxapay, &read, None).await.1["data"].clone();
    assert_eq!((&data["status"], &data["txs"][0]["amount"]), (&json!("underpaid"), &json!(4.8843)));

    oxapay.pay(ORDER);
    oxapay.callback(ORDER).currency("USD").send().await;
    let (_, headers, body) = received.lock().unwrap().pop().unwrap();
    assert_eq!(headers["hmac"].to_str().unwrap(), sign::oxapay_callback(oxapay.merchant_key(), &body));
    let body: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!((&body["status"], &body["currency"], &body["type"]), (&json!("Paid"), &json!("USD"), &json!("invoice")));

    oxapay.add("TU-LOST", 20_000, PayState::Paid);
    oxapay.add("TU-OPEN", 20_000, PayState::Waiting);
    let list = oxapay_call(&oxapay, "/payment?status=Paid&size=1&page=2", None).await.1["data"].clone();
    assert_eq!((&list["list"][0]["order_id"], &list["meta"]["total"]), (&json!(ORDER), &json!(2)));
    let none = oxapay_call(&oxapay, "/payment?to_date=5", None).await.1["data"].clone();
    assert_eq!(none["list"], json!([]));

    let mut personal = oxapay_order(&shop, "TU-NEW", 100_000);
    personal["email"] = "rina@example.test".into();
    assert_eq!(oxapay_call(&oxapay, "/payment/invoice", Some(personal)).await.0, 400);
    let url = format!("{}/payment/1", oxapay.base_url());
    let wrong = plain_client().get(url).header("merchant_api_key", "x").send().await.unwrap();
    assert_eq!((wrong.status().as_u16(), wrong.json::<Value>().await.unwrap()["status"].clone()), (403, json!(401)));
}

#[tokio::test]
async fn callbacks_can_lie_in_every_way() {
    let (tripay, duitku, oxapay) = (MockTripay::start().await, MockDuitku::start().await, MockOxapay::start().await);
    for till in [&*tripay, &*duitku, &*oxapay] {
        let deal = till.add(ORDER, 100_000, PayState::Paid);
        let right = till.callback(ORDER).message();
        assert_eq!(right.1, till.callback(ORDER).message().1, "the same twice");
        let has = |callback: blance_testkit::pay::Callback, wanted: &str| {
            let (headers, body) = callback.message();
            assert!(String::from_utf8_lossy(&body).contains(wanted), "{till:?}: no {wanted}");
            assert_ne!((&headers, &body), (&right.0, &right.1));
        };
        has(till.callback(ORDER).amount(1), "1");
        has(till.callback(ORDER).order("TU-OTHER"), "TU-OTHER");
        has(till.callback(ORDER).reference("STRANGE99"), "STRANGE99");
        has(till.callback(ORDER).change(|body| body["note"] = "extra".into()), "note");
        assert_ne!(till.callback(ORDER).state(PayState::Failed).message(), right);
        assert_ne!(till.callback(ORDER).forged().message(), right);
        let unsigned = till.callback(ORDER).unsigned().message();
        assert!(unsigned.0.len() < right.0.len() || unsigned.1.len() < right.1.len());
        let altered = till.callback(ORDER).altered_after_signing().message();
        assert_eq!((&altered.0, altered.1.len()), (&right.0, right.1.len()));
        assert_ne!(altered.1, right.1);
        assert_eq!(till.deal(ORDER).reference, deal.reference, "the provider's own books did not change");
    }
    let old = duitku.callback(ORDER).signed_with_md5().message().1;
    let signature = String::from_utf8_lossy(&old).split("signature=").nth(1).unwrap().to_owned();
    assert_eq!(signature.len(), 32);
    assert_ne!(duitku.callback(ORDER).signature_version(2).message(), duitku.callback(ORDER).message());
    assert_eq!(tripay.callback(ORDER).event("test").message().0["x-callback-event"], "test");
}

#[tokio::test]
async fn sixty_four_callbacks_are_under_way_at_once() {
    // Our side answers only when all of them have arrived.
    let (count, all) = (Arc::new(AtomicUsize::new(0)), Arc::new(tokio::sync::Barrier::new(64)));
    let own = Arc::clone(&count);
    let take = move || {
        let (count, all) = (Arc::clone(&own), Arc::clone(&all));
        async move {
            all.wait().await;
            count.fetch_add(1, Ordering::SeqCst);
            "{\"success\":true}"
        }
    };
    let shop = serve(Router::new().fallback(any(take))).await;
    let tripay = MockTripay::start().await;
    tripay.add(ORDER, 100_000, PayState::Paid);
    let replies = tripay.callback(ORDER).to(&shop.url()).send_at_once(64).await;
    assert_eq!((replies.len(), count.load(Ordering::SeqCst)), (64, 64));
    assert!(replies.iter().all(|reply| reply.status == 200 && reply.body == "{\"success\":true}"));
    assert_eq!(shop.connections_opened(), 64);
    let nobody = blance_testkit::free_port();
    assert!(tripay.callback(ORDER).to(&format!("http://{}/", nobody.addr())).try_send().await.is_err());
}

#[tokio::test]
async fn answers_can_be_lost_slow_broken_or_wrong() {
    let (tripay, (shop, _)) = (MockTripay::start().await, shop().await);
    let create = |order: &str| {
        let body = tripay_order(&tripay, &shop, order, 100_000);
        plain_client()
            .post(format!("{}/transaction/create", tripay.base_url()))
            .bearer_auth(tripay.api_key())
            .json(&body)
            .send()
    };
    // The payment exists although nobody heard of it: only the list can tell.
    tripay.fault(Operation::Create, Fault::LoseAnswer);
    assert!(create("TU-LOST").await.is_err());
    assert_eq!(tripay.deal("TU-LOST").state, PayState::Waiting);
    // This one never came to be.
    tripay.fault(Operation::Create, Fault::Close);
    assert!(create("TU-NEVER").await.is_err());
    tripay.fault(Operation::Create, Fault::Status(500, "upstream error".to_owned()));
    assert_eq!(create("TU-NEVER").await.unwrap().status(), 500);
    assert_eq!(tripay.deals().len(), 1);
    tripay.fault(Operation::Create, Fault::Slow(Duration::from_millis(20)));
    assert_eq!(create("TU-SLOW").await.unwrap().status(), 200);

    tripay.always(Operation::Read, Fault::Status(502, String::new()));
    let read = format!("{}/transaction/detail?reference={}", tripay.base_url(), tripay.deal("TU-LOST").reference);
    let ask = || plain_client().get(&read).bearer_auth(tripay.api_key()).send();
    assert_eq!(ask().await.unwrap().status(), 502);
    assert_eq!(ask().await.unwrap().status(), 502);
    tripay.heal();
    // The read-back says something else than the callback.
    tripay.pay("TU-LOST");
    tripay.reads_as("TU-LOST", |data| {
        data["amount"] = 1.into();
        data["merchant_ref"] = "TU-OTHER".into();
    });
    let answer: Value = ask().await.unwrap().json().await.unwrap();
    assert_eq!((&answer["data"]["amount"], &answer["data"]["merchant_ref"]), (&json!(1), &json!("TU-OTHER")));
    let sent = String::from_utf8(tripay.callback("TU-LOST").message().1.to_vec()).unwrap();
    assert!(sent.contains("\"total_amount\":100000"));
}

#[tokio::test]
async fn the_checkout_page_pays_tells_us_and_sends_the_customer_back() {
    let (duitku, (shop, received)) = (MockDuitku::start().await, shop().await);
    let now = blance_common::Clock::now(&blance_common::SystemClock).get();
    let (_, made) = duitku_create(&duitku, &duitku_order(&shop, ORDER, 100_000), 2, now).await;
    let checkout = text(&made["paymentUrl"]);
    let page = plain_client().get(checkout).send().await.unwrap().text().await.unwrap();
    assert!(page.contains(ORDER) && page.contains("<p id=\"amount\">100000</p>"));
    let paid = plain_client().post(format!("{checkout}/pay")).send().await.unwrap();
    let back = paid.headers()["location"].to_str().unwrap();
    assert!(paid.status() == 303 && back.contains(&format!("?merchantOrderId={ORDER}&resultCode=00&reference=")));
    assert_eq!((duitku.deal(ORDER).state, received.lock().unwrap().len()), (PayState::Paid, 1));
    assert_eq!(plain_client().get(format!("{}/checkout/none", duitku.url())).send().await.unwrap().status(), 404);
}
