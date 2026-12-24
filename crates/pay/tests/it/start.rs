//! Beginning a payment: what reaches the provider, what is written first, and what the customer gets.

use std::time::Duration;

use blance_common::Ms;
use blance_pay::{Failure, NewOrder};
use blance_shapes::{Code, OrderState};
use blance_store::names::PayMethod;
use blance_testkit::Fault;
use blance_testkit::pay::Operation;
use serde_json::json;

use crate::common::{MINUTE, Shop, bank, code, crypto, from, indonesia};

#[tokio::test]
async fn par_194_195_an_order_waits_for_money_with_everything_the_page_shows() {
    let shop = Shop::new().await;
    let budi = shop.customer("budi").await;
    let order = shop.start(&budi, bank(100_000)).await.unwrap();
    assert!(order.id.as_str().starts_with("TU-20261223-"), "{}", order.id);
    assert_eq!((order.state, order.rupiah, order.channel.as_deref()), (OrderState::Pending, 100_000, Some("QRIS2")));
    let deal = shop.tills.tripay.deal(order.id.as_str());
    assert_eq!(order.provider_ref.as_deref(), Some(deal.reference.as_str()));
    assert!(order.checkout_url().unwrap().contains(&deal.reference));
    assert_eq!(order.qr_text.as_deref(), Some("00020101021226mock5303360540"));
    assert_eq!((order.pay_code.as_deref(), order.fee.map(|f| f.whole_rupiah())), (None, Some(1_450)));
    assert_eq!(order.expires_at, order.created_at.plus(60 * MINUTE));
    assert_eq!(shop.trail(order.id).await, ["created", "pending"]);

    // PAR-242: what the bank provider is told, and nothing else about the customer.
    let sent = &deal.request;
    assert_eq!((&sent["customer_name"], &sent["customer_email"]), (&json!("budi"), &json!("budi@example.com")));
    assert_eq!(sent["callback_url"], "https://example.com/api/pay/webhook/tripay");
    assert_eq!(sent["return_url"], format!("https://example.com/pay/return/?o={}", order.id));
    assert_eq!(sent["order_items"][0]["name"], "Account credit Rp 100.000");
    assert!(sent.get("customer_phone").is_none());

    let virtual_account = NewOrder { channel: Some("bcava".to_owned()), ..bank(50_000) };
    let order = shop.start(&budi, virtual_account).await.unwrap();
    assert_eq!((order.pay_code.as_deref(), order.qr_text.as_deref()), (Some("57585748548596587"), None));
    shop.is_sound().await;
}

#[tokio::test]
async fn par_226_duitku_is_asked_with_the_version_from_the_settings() {
    for version in ["1", "2"] {
        let shop = Shop::with(&[("PAY_PROVIDER", "duitku"), ("DUITKU_SIGNATURE_VERSION", version)]).await;
        let budi = shop.customer("budi_01").await;
        let new = NewOrder { channel: None, phone: Some("+62 812-3456-789".to_owned()), ..bank(100_000) };
        let order = shop.start(&budi, new).await.unwrap();
        assert_eq!(order.signature_version, version.parse().ok());
        let deal = shop.tills.duitku.deal(order.id.as_str());
        assert_eq!(deal.signature_version.to_string(), version);
        assert_eq!(deal.return_url, "https://example.com/pay/return/", "Duitku adds its own words");
        let sent = &deal.request;
        assert_eq!((&sent["customerVaName"], &sent["phoneNumber"]), (&json!("budi01"), &json!("628123456789")));
        assert_eq!(sent["expiryPeriod"], 60);
        assert!(order.checkout_url().is_some() && order.qr_text.is_none());
    }
}

#[tokio::test]
async fn par_242_oxapay_learns_nothing_about_the_customer() {
    let shop = Shop::new().await;
    let budi = shop.customer("budi").await;
    let order = shop.pay.start(&budi.customer, crypto(100_000), &from("SG")).await.unwrap();
    let sent = shop.tills.oxapay.deal(order.id.as_str()).request.to_string();
    assert!(!sent.contains("budi"), "{sent}");
    // PAR-239: what was accepted, when and where.
    assert_eq!((order.notice_version.as_deref(), order.notice_at), (Some("1"), Some(order.created_at)));
    assert_eq!(order.country.map(|c| c.to_string()).as_deref(), Some("SG"));
    let sealed: Option<Vec<u8>> = shop.one(format!("SELECT contact_enc FROM orders WHERE id = '{}'", order.id)).await;
    assert_eq!(sealed, None);
}

#[tokio::test]
async fn par_081_the_same_form_makes_one_order_however_often_and_wherever_it_is_sent() {
    let shop = Shop::new().await;
    let other = shop.second().await;
    let (budi, sari) = (shop.customer("budi").await, shop.customer("sari").await);
    let new = bank(100_000);
    let network = indonesia();
    let starts = (0..16).map(|n| {
        let shop = if n % 2 == 0 { &shop } else { &other };
        shop.pay.start(&budi.customer, new.clone(), &network)
    });
    let orders: Vec<_> = futures(starts).await.into_iter().map(|order| order.unwrap().id).collect();
    assert!(orders.iter().all(|id| *id == orders[0]), "{orders:?}");
    assert_eq!(shop.tills.tripay.deals().len(), 1);

    let changed = NewOrder { rupiah: 250_000, ..new.clone() };
    assert_eq!(code(shop.start(&budi, changed).await), Code::IdempotencyConflict);
    // The token belongs to one customer: with somebody else it is a form of their own.
    assert_ne!(shop.start(&sari, new).await.unwrap().id, orders[0]);
    assert_eq!(code(shop.start(&budi, NewOrder { form: "x".to_owned(), ..bank(50_000) }).await), Code::InvalidRequest);
}

async fn futures<F: Future>(all: impl Iterator<Item = F>) -> Vec<F::Output> {
    futures_util::future::join_all(all).await
}

// PAR-205, PAR-196, PAR-241
#[tokio::test]
async fn par_205_channels_phones_and_addresses_are_checked_before_anything_is_written() {
    let shop = Shop::new().await;
    let budi = shop.customer("budi").await;
    let nobody = shop.customer_with("nobody", |new| new.email = None).await;
    let unsure = shop.customer_with("unsure", |new| new.verified = false).await;
    let with = |change: &dyn Fn(&mut NewOrder)| {
        let mut new = bank(100_000);
        change(&mut new);
        new
    };
    let channel = |code: &str| {
        let code = code.to_owned();
        with(&move |new| new.channel = Some(code.clone()))
    };
    for (who, new, wanted) in [
        (&budi, with(&|n| n.channel = None), Code::ChannelRequired),
        (&budi, channel(" "), Code::ChannelRequired),
        (&budi, channel("ALFAMART"), Code::ChannelInvalid),
        (&budi, channel("PERMATAVA"), Code::ChannelInvalid),
        (&budi, channel("OVO"), Code::PhoneRequired),
        (&budi, with(&|n| n.phone = Some("123".to_owned())), Code::PhoneInvalid),
        (&budi, with(&|n| n.email = Some("budi@".to_owned())), Code::EmailInvalid),
        (&nobody, bank(100_000), Code::EmailRequired),
        (&unsure, bank(100_000), Code::EmailRequired),
        (&budi, bank(19_999), Code::AmountTooLow),
        (&budi, bank(5_000_001), Code::AmountTooHigh),
        (&budi, bank(0), Code::AmountInvalid),
        (&budi, bank(-5), Code::AmountInvalid),
        (&budi, NewOrder { method: PayMethod::Crypto, ..bank(100_000) }, Code::CryptoNotAllowed),
    ] {
        assert_eq!(code(shop.start(who, new).await), wanted, "{wanted}");
    }
    assert_eq!((shop.count("orders").await, shop.tills.tripay.deals().len()), (0, 0));

    // Another receipt address, and the phone that OVO needs, reach the provider and are sealed here.
    let new = with(&|n| {
        (n.channel, n.phone) = (Some("OVO".to_owned()), Some("0812 3456 789".to_owned()));
        n.email = Some(" kantor@example.com ".to_owned());
    });
    let order = shop.start(&nobody, new).await.unwrap();
    let sent = shop.tills.tripay.deal(order.id.as_str()).request;
    assert_eq!(
        (&sent["customer_email"], &sent["customer_phone"]),
        (&json!("kantor@example.com"), &json!("08123456789"))
    );
    let file = shop.pay.file(order.id, &shop.operator("ayu", blance_accounts::Role::Staff).await.visit).await.unwrap();
    assert_eq!(
        (file.contact.email.as_str(), file.contact.phone.as_deref()),
        ("kantor@example.com", Some("08123456789"))
    );
    assert_eq!(format!("{:?}", file.contact), "Contact([private])");
}

#[tokio::test]
async fn par_204_only_active_accounts_begin_a_payment() {
    let shop = Shop::new().await;
    let budi = shop.customer("budi").await;
    for state in ["frozen", "closing", "erased"] {
        shop.sql(format!("UPDATE users SET state = '{state}'")).await;
        // The page was opened before that happened.
        assert_eq!(code(shop.start(&budi, bank(50_000)).await), Code::AccountOnHold, "{state}");
    }
    assert_eq!(shop.count("orders").await, 0);
}

#[tokio::test]
async fn par_194_whatever_goes_wrong_at_the_provider_leaves_a_failed_order() {
    let faults = [
        Fault::Status(500, "down".to_owned()),
        Fault::Close,
        Fault::CutShort,
        Fault::Page,
        Fault::Redirect("https://elsewhere.example/".to_owned()),
        Fault::Status(200, r#"{"success":false,"message":"no to budi@example.com"}"#.to_owned()),
        Fault::Status(
            200,
            r#"{"success":true,"data":{"reference":"T1","checkout_url":"javascript:alert(1)"}}"#.to_owned(),
        ),
        Fault::Status(200, r#"{"success":true,"data":{"checkout_url":"https://pay.example/1"}}"#.to_owned()),
        Fault::Status(
            200,
            r#"{"success":true,"data":{"reference":"T1","merchant_ref":"TU-1","checkout_url":"https://a.b"}}"#
                .to_owned(),
        ),
    ];
    for fault in faults {
        let shop = Shop::new().await;
        let budi = shop.customer("budi").await;
        shop.pay.channels(100_000, MINUTE).await.unwrap();
        shop.tills.tripay.fault(Operation::Create, fault.clone());
        let error = shop.start(&budi, bank(100_000)).await.unwrap_err();
        assert_eq!(error.code(), Code::PaymentUnavailable, "{fault:?}");
        assert!(error.to_string().contains("Nothing was charged"), "PAR-082: {error}");
        let id = shop.one::<String>("SELECT id FROM orders").await.parse().unwrap();
        let order = shop.pay.view(&budi.customer, id, false).await.unwrap();
        assert_eq!((order.state, order.failure()), (OrderState::Failed, Some(Failure::NotStarted)), "{fault:?}");
        assert!(!order.last_error.unwrap().contains("budi@"), "{fault:?}");
        // The next try is a new order with a new number.
        assert_ne!(shop.start(&budi, bank(100_000)).await.unwrap().id, id);
        let redirected = matches!(fault, Fault::Redirect(_));
        assert_eq!(shop.told().await.contains(&"oddity"), redirected, "{fault:?}");
    }
}

#[tokio::test]
async fn par_081_a_customer_who_closes_the_browser_still_has_an_order() {
    let shop = Shop::new().await;
    let budi = shop.customer("budi").await;
    let gate = blance_testkit::Gate::new();
    shop.pay.channels(100_000, MINUTE).await.unwrap();
    shop.tills.tripay.fault(Operation::Create, Fault::Hold(gate.clone()));
    let (pay, customer) = (shop.pay.clone(), budi.customer.clone());
    let task = tokio::spawn(async move { pay.start(&customer, bank(100_000), &indonesia()).await });
    gate.reached().await;
    task.abort();
    let _ = task.await;
    gate.open();
    // Also a server that stops waits for it.
    shop.stop.now();
    assert!(shop.stop.wait(10 * MINUTE).await);
    let id = shop.one::<String>("SELECT id FROM orders").await.parse().unwrap();
    assert_eq!(shop.state(id).await, "pending");
}

#[tokio::test]
async fn a_cancel_while_the_page_is_being_made_keeps_the_number_for_late_money() {
    let shop = Shop::new().await;
    let budi = shop.customer("budi").await;
    let gate = blance_testkit::Gate::new();
    shop.pay.channels(100_000, MINUTE).await.unwrap();
    shop.tills.tripay.fault(Operation::Create, Fault::Hold(gate.clone()));
    let (pay, customer) = (shop.pay.clone(), budi.customer.clone());
    let task = tokio::spawn(async move { pay.start(&customer, bank(100_000), &indonesia()).await });
    gate.reached().await;
    let id = shop.one::<String>("SELECT id FROM orders").await.parse().unwrap();
    shop.pay.cancel(&budi.customer, id).await.unwrap();
    gate.open();
    let order = task.await.unwrap().unwrap();
    assert_eq!((order.state, order.checkout_url()), (OrderState::Cancelled, None));
    shop.paid(id).await;
    assert_eq!((shop.state(id).await.as_str(), shop.balance(&budi).await), ("credited", 100_000));
}

// PAR-207, PAR-089
#[tokio::test]
async fn par_207_orders_are_private_and_cancelled_only_while_they_are_open() {
    let shop = Shop::new().await;
    let (budi, sari) = (shop.customer("budi").await, shop.customer("sari").await);
    let id = shop.waiting(&budi).await;
    assert_eq!(code(shop.pay.view(&sari.customer, id, true).await), Code::NotFound);
    assert_eq!(code(shop.pay.cancel(&sari.customer, id).await), Code::NotFound);
    assert_eq!(
        code(shop.pay.view(&budi.customer, blance_common::OrderId::new(Ms::new(0)), true).await),
        Code::NotFound
    );
    let order = shop.pay.cancel(&budi.customer, id).await.unwrap();
    assert_eq!((order.state, order.checkout_url()), (OrderState::Cancelled, None));
    assert_eq!(code(shop.pay.cancel(&budi.customer, id).await), Code::NotCancellable);
}

#[tokio::test]
async fn a_reference_that_another_order_has_goes_to_an_operator() {
    let shop = Shop::new().await;
    let budi = shop.customer("budi").await;
    let first = shop.waiting(&budi).await;
    let reference = shop.text(first, "provider_ref").await;
    let body = json!({"success": true, "data": {"reference": reference, "checkout_url": "https://pay.example/1"}});
    shop.tills.tripay.fault(Operation::Create, Fault::Status(200, body.to_string()));
    assert_eq!(code(shop.start(&budi, bank(50_000)).await), Code::PaymentUnavailable);
    let sql = "SELECT count(*) FROM orders WHERE state = 'needs_review' AND review_reason = 'duplicate_reference'";
    assert_eq!(shop.one::<i64>(sql).await, 1, "PAR-213");
    assert_eq!(shop.told().await, ["payment_problem", "order_review"]);
}

#[tokio::test]
async fn par_194_a_browser_that_goes_away_while_the_order_is_written_leaves_no_created_order() {
    let shop = Shop::new().await;
    let budi = shop.customer("budi").await;
    shop.pay.channels(100_000, MINUTE).await.unwrap();
    let new = bank(100_000);
    let lock = rusqlite::Connection::open(shop.path()).unwrap();
    lock.execute_batch("PRAGMA busy_timeout = 5000; BEGIN IMMEDIATE").unwrap();
    // The browser goes away while the database is busy for a moment.
    let gone = tokio::time::timeout(Duration::from_millis(700), shop.start(&budi, new.clone())).await;
    assert!(gone.is_err());
    lock.execute_batch("ROLLBACK").unwrap();
    let sql = "SELECT count(*) FROM orders WHERE state = 'pending'";
    blance_testkit::eventually(10 * Duration::from_secs(1), async || shop.one::<i64>(sql).await == 1).await;
    let orders = shop.count("orders").await;
    let calls = shop.tills.tripay.seen().iter().filter(|c| c.path.ends_with("/transaction/create")).count();
    let again = shop.start(&budi, new).await;
    let again = again.map(|o| (o.state, o.checkout_url().map(str::to_owned)));
    let created: i64 = shop.one("SELECT count(*) FROM orders WHERE state = 'created'").await;
    assert_eq!(created, 0, "{orders} order, {calls} calls to the provider; the same form again: {again:?}");
}

#[tokio::test]
async fn par_194_the_same_form_goes_on_where_a_server_died_and_only_once() {
    let shop = Shop::new().await;
    let budi = shop.customer("budi").await;
    let new = bank(100_000);
    let first = shop.start(&budi, new.clone()).await.unwrap();
    // As if the server had died before it asked the provider.
    let undo = "UPDATE orders SET state = 'created', provider_ref = NULL, checkout_url = NULL";
    shop.sql(undo).await;
    let calls = || shop.tills.tripay.seen().iter().filter(|c| c.path.ends_with("/transaction/create")).count();
    let order = shop.start(&budi, new.clone()).await.unwrap();
    assert_eq!((order.state, calls()), (OrderState::Created, 1), "another server may still be working on it");
    shop.later(MINUTE);
    let result = shop.start(&budi, new.clone()).await;
    assert_eq!(calls(), 2, "{result:?}");
    // The stand-in knows this number already, as a provider does when only its answer was lost.
    assert_eq!(code(result), Code::PaymentUnavailable);
    shop.sql(undo).await;
    assert_eq!(shop.start(&budi, new).await.unwrap().state, OrderState::Created);
    assert_eq!(calls(), 2, "one more try, not one for every click");
    shop.paid(first.id).await;
    assert_eq!(shop.balance(&budi).await, 100_000);
}
