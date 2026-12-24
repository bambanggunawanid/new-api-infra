//! Nothing personal and no secret in the log or in stored messages (PAR-223, PAR-243).
//!
//! A program of its own: transactions run in the thread of the database, so only a log for the whole process sees them.
#![allow(clippy::unwrap_used, clippy::panic, dead_code, reason = "helper functions of tests are not seen as tests")]

#[path = "it/common.rs"]
mod common;

use std::io::Write;
use std::sync::{Arc, LazyLock, Mutex};

use blance_pay::NewOrder;
use blance_testkit::Fault;
use blance_testkit::pay::Operation;
use common::{MINUTE, Shop, bank};
use serde_json::json;

#[derive(Clone, Default)]
struct Log(Arc<Mutex<Vec<u8>>>);

/// Everything that was logged in this process since the first test asked for it.
static LOG: LazyLock<Log> = LazyLock::new(|| {
    let log = Log::default();
    let writer = log.clone();
    let subscriber = tracing_subscriber::fmt()
        .json()
        .with_max_level(tracing::Level::TRACE)
        .with_writer(move || writer.clone())
        .finish();
    tracing::subscriber::set_global_default(subscriber).unwrap();
    log
});

impl Log {
    fn text(&self) -> String {
        String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
    }
}

impl Write for Log {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[tokio::test]
async fn par_243_the_log_of_a_whole_payment_has_no_secret_and_no_person() {
    LazyLock::force(&LOG);
    let shop = Shop::new().await;
    let rina = shop.customer("rina.putri").await;
    let new = NewOrder {
        phone: Some("0812 3456 7890".to_owned()),
        email: Some("kantor@example.com".to_owned()),
        ..bank(100_000)
    };
    let id = shop.start(&rina, new).await.unwrap().id;
    let echo = r#"{"success":false,"message":"wrong key DEV-mock-api-key for kantor@example.com, call 081234567890"}"#;
    shop.tills.tripay.fault(Operation::Read, Fault::Status(400, echo.replace("DEV-mock-api-key", &"ab".repeat(32))));
    shop.paid(id).await;
    shop.notify(shop.tills.tripay.callback(id.as_str()).forged(), "tripay").await;
    let evil = shop.tills.tripay.callback(id.as_str()).order("x\n{\"level\":\"ERROR\"} kantor@example.com");
    shop.notify(evil, "tripay").await;
    shop.later(3 * MINUTE);
    shop.pay.poll_due().await;
    let coin = shop.waiting_crypto(&rina).await;
    shop.tills.oxapay.pay(coin.as_str());
    shop.notify(shop.tills.oxapay.callback(coin.as_str()), "oxapay").await;
    assert_eq!(shop.balance(&rina).await, 200_000);

    let written = LOG.text();
    let ours: String = written.lines().filter(|line| line.contains("blance_pay")).collect::<Vec<_>>().join("\n");
    assert!(ours.contains(id.as_str()) && ours.contains("credited"), "the log says what happened");
    let kept: String = shop.one("SELECT group_concat(body, ' ') || group_concat(kind, ' ') FROM order_payloads").await;
    let trail: String = shop.one("SELECT group_concat(note, ' ') FROM order_events").await;
    let error = shop.text(id, "last_error").await;
    let abab = "ab".repeat(32);
    for (place, text) in [("log", &ours), ("messages", &kept), ("trail", &trail), ("last error", &error)] {
        for gone in [
            "rina",
            "kantor@",
            "081234567890",
            "0812 3456",
            "DEV-mock-api-key",
            "mock-private-key",
            "TEST-MERCHANT-KEY",
            "TSenderExample",
            abab.as_str(),
        ] {
            assert!(!text.contains(gone), "{gone} in {place}: {text}");
        }
    }
    for line in ours.lines() {
        assert!(serde_json::from_str::<serde_json::Value>(line).is_ok(), "one line for one event: {line}");
    }
}

#[tokio::test]
async fn par_243_an_error_that_repeats_the_phone_and_the_address_is_kept_without_them() {
    LazyLock::force(&LOG);
    let shop = Shop::new().await;
    shop.set("pay.open_orders", json!(50)).await;
    let mut leaks = Vec::new();
    for (n, (phone, email)) in [
        ("081234567890", "rina@example.com"),
        ("8123456789", "rina@example.com"),
        ("0215551234", "rina@example.com"),
        ("+6591234567", "rina@example.com"),
        ("081234567890", "budi.santoso'99@example.com"),
        ("081234567890", "siti!aminah@example.com"),
    ]
    .into_iter()
    .enumerate()
    {
        let budi = shop.customer(&format!("c{n}")).await;
        let echo = json!({"success": false, "message": format!("The data {phone} / {email} was not accepted")});
        shop.pay.channels(100_000, std::time::Duration::from_secs(60)).await.unwrap();
        shop.tills.tripay.fault(Operation::Create, Fault::Status(400, echo.to_string()));
        let new = NewOrder { phone: Some(phone.to_owned()), email: Some(email.to_owned()), ..bank(100_000) };
        assert!(shop.start(&budi, new).await.is_err());
        let last: String = shop.one("SELECT last_error FROM orders ORDER BY rowid DESC LIMIT 1").await;
        let trail: String = shop.one("SELECT note FROM order_events ORDER BY id DESC LIMIT 1").await;
        let name = email.split(['\'', '!', '@']).next().unwrap();
        let written = LOG.text();
        let ours: String = written
            .lines()
            .rfind(|l| l.contains("blance_pay") && l.contains("no payment page"))
            .unwrap_or("")
            .to_owned();
        for gone in [phone, name] {
            if last.contains(gone) || trail.contains(gone) || ours.contains(gone) {
                leaks.push(format!(
                    "{gone}: last_error {}, trail {}, log {}",
                    last.contains(gone),
                    trail.contains(gone),
                    ours.contains(gone)
                ));
            }
        }
    }
    assert!(leaks.is_empty(), "{leaks:#?}");
}

#[tokio::test]
async fn an_answer_about_another_payment_puts_no_person_into_the_log() {
    LazyLock::force(&LOG);
    let shop = Shop::new().await;
    let budi = shop.customer("budi").await;
    let id = shop.waiting(&budi).await;
    shop.tills.tripay.reads_as(id.as_str(), |data| {
        data["merchant_ref"] = format!("rina@example.com 081234567890 {}", "x".repeat(500_000)).into();
    });
    shop.paid(id).await;
    let written = LOG.text();
    let line = written.lines().filter(|l| l.contains("another payment")).max_by_key(|l| l.len()).unwrap();
    assert!(
        !line.contains("rina@example.com") && line.len() < 2_000,
        "address in the log: {}, one line of {} bytes",
        line.contains("rina@example.com"),
        line.len()
    );
}

#[test]
fn an_order_that_is_printed_for_debugging_shows_no_person() {
    let new = NewOrder {
        phone: Some("081234567890".to_owned()),
        email: Some("rina@example.com".to_owned()),
        ..bank(100_000)
    };
    let text = format!("{new:?}");
    assert!(!text.contains("081234567890") && !text.contains("rina@"), "{text}");
}
