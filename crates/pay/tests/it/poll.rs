//! The job: it finds what no callback told, and ends what has run out.

use std::time::Duration;

use blance_common::{Env, Stop};
use blance_pay::{Config, Deps, Pay};
use blance_store::{jobs, names};
use blance_testkit::Fault;
use blance_testkit::pay::{Operation, PayState};
use serde_json::json;

use crate::common::{HOUR, MINUTE, Shop};

/// Questions about payments that Tripay has got.
fn questions(shop: &Shop) -> usize {
    shop.tills.tripay.seen().iter().filter(|call| call.path.ends_with("/transaction/detail")).count()
}

#[tokio::test]
async fn par_233_a_lost_callback_is_found_and_the_questions_become_rarer() {
    let shop = Shop::new().await;
    let budi = shop.customer("budi").await;
    let id = shop.waiting(&budi).await;
    let mut asked = Vec::new();
    for _ in 0..(4 * 60) {
        shop.later(MINUTE);
        let before = questions(&shop);
        shop.pay.poll_due().await;
        asked.push(questions(&shop) - before);
    }
    let sum = |from: usize, to: usize| asked[from..to].iter().sum::<usize>();
    assert_eq!((asked[0], sum(1, 14)), (0, 13), "not in the first two minutes, then every minute: {asked:?}");
    assert_eq!(sum(14, 64), 10, "every five minutes, and once more at the end");
    assert_eq!(shop.state(id).await, "expired");
    assert_eq!(sum(65, 240), 2, "then every hour");

    shop.tills.tripay.pay(id.as_str());
    shop.later(HOUR);
    assert_eq!(shop.pay.poll_due().await.credited, 1);
    assert_eq!((shop.state(id).await.as_str(), shop.balance(&budi).await), ("credited", 100_000));
    shop.later(HOUR);
    assert_eq!(shop.pay.poll_due().await.asked, 0, "nothing is asked about what is credited");
}

#[tokio::test]
async fn par_233_a_day_after_its_end_an_order_is_left_alone() {
    let shop = Shop::new().await;
    let budi = shop.customer("budi").await;
    let id = shop.waiting(&budi).await;
    shop.pay.cancel(&budi.customer, id).await.unwrap();
    shop.later(HOUR);
    assert_eq!(shop.pay.poll_due().await.asked, 1);
    shop.later(24 * HOUR);
    assert_eq!(shop.pay.poll_due().await.asked, 0);
    // A callback still works.
    shop.paid(id).await;
    assert_eq!(shop.balance(&budi).await, 100_000);
}

#[tokio::test]
async fn par_234_the_last_question_finds_money_that_came_at_the_last_minute() {
    let shop = Shop::new().await;
    let budi = shop.customer("budi").await;
    let (paid, unpaid) = (shop.waiting(&budi).await, shop.waiting(&budi).await);
    shop.later(58 * MINUTE);
    shop.pay.poll_due().await;
    shop.tills.tripay.pay(paid.as_str());
    shop.later(4 * MINUTE);
    assert_eq!(shop.state(unpaid).await, "pending", "the time is over, but five minutes are left");
    shop.later(3 * MINUTE + Duration::from_secs(1));
    let report = shop.pay.poll_due().await;
    assert_eq!((report.credited, report.expired), (1, 1));
    assert_eq!((shop.state(paid).await.as_str(), shop.state(unpaid).await.as_str()), ("credited", "expired"));
}

#[tokio::test]
async fn par_214_an_order_that_never_reached_the_provider_fails_after_ten_minutes() {
    let shop = Shop::new().await;
    let budi = shop.customer("budi").await;
    let id = shop.order_with(&budi, |new| (new.state, new.provider_ref) = ("created", None)).await;
    shop.later(9 * MINUTE);
    shop.pay.poll_due().await;
    assert_eq!(shop.state(id).await, "created");
    shop.later(MINUTE);
    assert_eq!(shop.pay.poll_due().await.failed, 1);
    assert_eq!(shop.state(id).await, "failed");
}

#[tokio::test]
async fn the_providers_own_end_of_a_payment_is_taken_over() {
    let shop = Shop::with(&[("PAY_PROVIDER", "duitku")]).await;
    let budi = shop.customer("budi").await;
    let (failed, expired) = (shop.waiting(&budi).await, shop.waiting_crypto(&budi).await);
    shop.tills.duitku.set(failed.as_str(), PayState::Failed);
    shop.tills.oxapay.set(expired.as_str(), PayState::Expired);
    shop.later(3 * MINUTE);
    let report = shop.pay.poll_due().await;
    assert_eq!((report.failed, report.expired), (1, 1));
    let order = shop.pay.view(&budi.customer, failed, false).await.unwrap();
    assert_eq!(order.failure(), Some(blance_pay::Failure::NotPaid), "02 before the deadline is not the time");
    assert_eq!(shop.state(expired).await, "expired");
}

#[tokio::test]
async fn a_silent_provider_is_left_alone_after_five_questions_and_does_not_stop_the_others() {
    let shop = Shop::new().await;
    shop.set("pay.open_orders", serde_json::json!(50)).await;
    let budi = shop.customer("budi").await;
    let coin = shop.waiting_crypto(&budi).await;
    for _ in 0..20 {
        shop.order(&budi).await;
    }
    shop.tills.tripay.always(Operation::Read, Fault::Close);
    shop.tills.oxapay.pay(coin.as_str());
    shop.later(3 * MINUTE);
    let report = shop.pay.poll_due().await;
    assert_eq!((report.credited, report.verdict()), (1, Ok(())));
    assert!((5..=8).contains(&report.unanswered), "at most four are on their way: {report:?}");

    // Now nobody answers: that is an error of the job.
    shop.later(MINUTE);
    let error = shop.pay.poll_due().await.verdict().unwrap_err();
    assert!(error.starts_with("No provider answered any of "), "{error}");
}

#[tokio::test]
async fn a_clear_no_about_one_payment_is_no_fault_of_the_provider() {
    let shop = Shop::with(&[("PAY_PROVIDER", "duitku")]).await;
    let budi = shop.customer("budi").await;
    shop.tills.duitku.fault(Operation::Create, Fault::Status(500, String::new()));
    assert!(shop.start(&budi, crate::common::bank(50_000)).await.is_err());
    // Duitku says every hour that it does not know this payment.
    shop.later(HOUR);
    let report = shop.pay.poll_due().await;
    assert_eq!((report.asked, report.unanswered, report.outages, report.verdict()), (1, 1, 0, Ok(())));
    // It does not keep the doors closed after a restore either.
    let now = shop.store.now();
    shop.write(move |tx| blance_pay::ask_for_reconcile(tx, now)).await;
    assert_eq!(shop.pay.reconcile(now).await.unwrap().problems, Vec::<String>::new());
    assert!(shop.start(&budi, crate::common::bank(50_000)).await.is_ok());
    shop.tills.duitku.always(Operation::Read, Fault::Close);
    shop.write(move |tx| blance_pay::ask_for_reconcile(tx, now)).await;
    let problems = shop.pay.reconcile(now).await.unwrap().problems;
    assert!(problems.len() == 1 && problems[0].starts_with("no answer about TU-2026"), "{problems:?}");
    assert!(shop.read(blance_pay::is_waiting_for_reconcile).await);
}

#[tokio::test]
async fn par_235_a_customer_who_looks_asks_after_fifteen_seconds() {
    let shop = Shop::new().await;
    let budi = shop.customer("budi").await;
    let id = shop.waiting(&budi).await;
    shop.tills.tripay.pay(id.as_str());
    let look = |refresh| shop.pay.view(&budi.customer, id, refresh);
    assert_eq!(look(false).await.unwrap().state.as_str(), "pending");
    shop.tills.tripay.fault(Operation::Read, Fault::Status(500, String::new()));
    assert_eq!(look(true).await.unwrap().state.as_str(), "pending", "the page works when the provider does not");
    shop.later(Duration::from_secs(14));
    assert_eq!(look(true).await.unwrap().state.as_str(), "pending");
    assert_eq!(questions(&shop), 1);
    shop.later(Duration::from_secs(1));
    assert_eq!(look(true).await.unwrap().state.as_str(), "credited");
}

#[tokio::test]
async fn payments_8_the_jobs_and_who_runs_them() {
    let shop = Shop::new().await;
    let jobs = shop.pay.jobs();
    let names: Vec<_> = jobs.iter().map(|job| (job.name, job.active_only)).collect();
    assert_eq!(names, [("payments", true), ("payments_silent", false), ("payments_reconcile", true)]);
    let budi = shop.customer("budi").await;
    let id = shop.waiting(&budi).await;
    shop.tills.tripay.pay(id.as_str());
    let now = shop.later(3 * MINUTE);
    for job in jobs {
        assert_eq!((job.run)(now).await, Ok(()), "{}", job.name);
    }
    assert_eq!(shop.balance(&budi).await, 100_000);
}

#[tokio::test]
async fn par_121_operators_hear_when_nobody_checks_payments_for_ten_minutes() {
    let shop = Shop::new().await;
    let budi = shop.customer("budi").await;
    let watch = shop.pay.jobs().remove(1);
    let watch = async || (watch.run)(shop.store.now()).await.unwrap();
    shop.write(|tx| jobs::finished(tx, "payments", None, None)).await;
    shop.later(HOUR);
    watch().await;
    assert_eq!(shop.told().await, Vec::<&str>::new(), "no payment waits, so nobody misses the job");
    shop.waiting(&budi).await;
    shop.later(9 * MINUTE);
    watch().await;
    assert_eq!(shop.told().await.len(), 0);
    shop.later(2 * MINUTE);
    watch().await;
    shop.later(MINUTE);
    watch().await;
    assert_eq!(shop.told().await, ["payments_silent"], "once for each silence");
    shop.write(|tx| jobs::finished(tx, "payments", None, None)).await;
    watch().await;
    assert_eq!(shop.told().await.len(), 0);
}

#[tokio::test]
async fn an_order_of_the_sandbox_is_not_asked_for_in_production() {
    let shop = Shop::new().await;
    let budi = shop.customer("budi").await;
    let id = shop.order(&budi).await;
    let live = Env::from_pairs([
        ("SITE_URL", "https://example.com"),
        ("PAY_PROVIDER", "tripay"),
        ("TRIPAY_MODE", "production"),
        ("TRIPAY_MERCHANT_CODE", "T1"),
        ("TRIPAY_API_KEY", "a"),
        ("TRIPAY_PRIVATE_KEY", "p"),
    ]);
    let config = Config::from_env(&live).unwrap();
    assert_eq!(config.mode(names::PayProvider::Tripay), Some(names::PayMode::Production));
    let pay = Pay::new(Deps { store: shop.store.clone(), config, stop: Stop::new() }).unwrap();
    shop.later(3 * MINUTE);
    assert_eq!(pay.poll_due().await.unanswered, 1);
    assert!(shop.text(id, "last_error").await.contains("made in sandbox mode, but tripay runs in production mode"));
}

#[tokio::test]
async fn an_absurd_amount_goes_to_review_and_does_not_stop_the_job_for_everybody() {
    let shop = Shop::new().await;
    let (budi, sari) = (shop.customer("budi").await, shop.customer("sari").await);
    let (bad, other) = (shop.waiting(&budi).await, shop.waiting(&sari).await);
    shop.tills.tripay.reads_as(bad.as_str(), |data| data["amount"] = json!(10_000_000_000_000_i64));
    let reply = shop.paid(bad).await;
    shop.later(66 * MINUTE);
    let first = shop.pay.poll_due().await;
    for _ in 0..30 {
        shop.later(6 * MINUTE);
        shop.pay.poll_due().await;
    }
    assert_eq!(
        (shop.state(bad).await.as_str(), shop.state(other).await.as_str()),
        ("needs_review", "expired"),
        "four hours after the start; answer {}, first round {first:?}, told {:?}",
        reply.body,
        shop.told().await
    );
}

#[tokio::test]
async fn an_absurd_fee_does_not_end_the_task() {
    let shop = Shop::new().await;
    let budi = shop.customer("budi").await;
    let id = shop.waiting(&budi).await;
    shop.tills.tripay.pay(id.as_str());
    shop.tills.tripay.reads_as(id.as_str(), |data| {
        (data["amount"], data["fee_customer"]) = ("-9000000e12".into(), "9000000e12".into());
    });
    shop.later(3 * MINUTE);
    let pay = shop.pay.clone();
    let round = tokio::spawn(async move { pay.poll_due().await }).await;
    assert!(round.is_ok(), "{round:?}");
}

#[tokio::test]
async fn a_hundred_orders_of_a_provider_without_keys_do_not_starve_the_others() {
    let shop = Shop::with(&[("DUITKU_MERCHANT_CODE", ""), ("DUITKU_API_KEY", "")]).await;
    let (budi, sari) = (shop.customer("budi").await, shop.customer("sari").await);
    for _ in 0..100 {
        shop.order_with(&sari, |new| {
            (new.provider, new.state, new.channel) = ("duitku", "cancelled", None);
            new.expires_in = 2 * HOUR;
        })
        .await;
    }
    let id = shop.waiting(&budi).await;
    shop.tills.tripay.pay(id.as_str());
    shop.later(3 * MINUTE);
    let mut rounds = 0;
    while shop.balance(&budi).await == 0 && rounds < 200 {
        shop.pay.poll_due().await;
        shop.later(MINUTE);
        rounds += 1;
    }
    // Late money, and no callback.
    let late = shop.waiting(&budi).await;
    shop.pay.cancel(&budi.customer, late).await.unwrap();
    shop.tills.tripay.pay(late.as_str());
    shop.a_day_of_polls().await;
    shop.a_day_of_polls().await;
    assert!(
        rounds <= 2 && shop.state(late).await == "credited",
        "credited after {rounds} rounds of a minute; the late payment is {} after two days, asked {} times",
        shop.state(late).await,
        shop.one::<i64>(format!("SELECT checks FROM orders WHERE id = '{late}'")).await
    );
}

#[tokio::test]
async fn a_provider_that_refuses_our_key_or_address_is_told_to_operators() {
    let shop = Shop::new().await;
    let mut paid = Vec::new();
    for name in ["budi", "sari", "dewi", "agus", "putu", "wayan"] {
        let buyer = shop.customer(name).await;
        paid.push(shop.waiting(&buyer).await);
        shop.tills.tripay.pay(paid.last().unwrap().as_str());
    }
    let refused = r#"{"success":false,"message":"Unauthorized IP address"}"#.to_owned();
    shop.tills.tripay.always(Operation::Read, Fault::Status(403, refused));
    let mut errors = 0;
    for _ in 0..12 {
        shop.later(6 * MINUTE);
        errors += u32::from(shop.pay.poll_due().await.verdict().is_err());
    }
    let told = shop.told().await;
    assert!(
        errors > 0 || !told.is_empty(),
        "72 minutes of 403 for six paid orders: {errors} rounds with an error, told {told:?}, first order {}",
        shop.state(paid[0]).await
    );
}

#[tokio::test]
async fn an_answer_that_cannot_be_applied_counts_as_asked_and_the_others_go_on() {
    let shop = Shop::new().await;
    let (budi, sari) = (shop.customer("budi").await, shop.customer("sari").await);
    let (bad, other) = (shop.waiting(&budi).await, shop.waiting(&sari).await);
    shop.tills.tripay.pay(bad.as_str());
    let sql = "CREATE TRIGGER broken BEFORE UPDATE OF state ON orders WHEN new.state = 'credited'
               BEGIN SELECT RAISE(ABORT, 'broken'); END";
    shop.sql(sql).await;
    shop.later(66 * MINUTE);
    let report = shop.pay.poll_due().await;
    assert_eq!((report.expired, report.error.is_some()), (2, true), "{report:?}");
    assert_eq!(shop.state(other).await, "expired");
    assert!(shop.text(bad, "last_error").await.contains("could not be applied"));
    shop.sql("DROP TRIGGER broken").await;
    assert_eq!(shop.pay.poll_due().await.asked, 0, "it waits for its turn like every other");
    shop.later(HOUR);
    assert_eq!(shop.pay.poll_due().await.credited, 1);
    assert_eq!(shop.balance(&budi).await, 100_000);
}
