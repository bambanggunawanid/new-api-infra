//! Money arrives: one credit, and only when everything fits.

use blance_accounts::Role;
use blance_shapes::{Code, Live, OrderState};
use blance_testkit::pay::{Operation, PayState};
use blance_testkit::{Fault, Gate};
use futures_util::future::{join, join_all};
use serde_json::json;

use crate::common::{HOUR, MINUTE, Shop, bank};

// PAR-215, PAR-212
/// PAR-203: a rupiah paid is a rupiah of credit.
#[tokio::test]
async fn par_215_a_paid_order_becomes_credit_ledger_row_and_notice_in_one_step() {
    let shop = Shop::new().await;
    let budi = shop.customer("budi").await;
    let (_, mut live) = shop.store.listen(budi.user).await.unwrap();
    let id = shop.waiting(&budi).await;
    let reply = shop.paid(id).await;
    assert_eq!((reply.status, reply.body.as_str()), (200, r#"{"success":true}"#));
    assert_eq!(shop.balance(&budi).await, 100_000, "PAR-202: exactly what was paid");
    let row: String = shop.one("SELECT kind || ' ' || ref || ' ' || actor || ' ' || amount FROM ledger").await;
    assert_eq!(row, format!("topup {id} payment:tripay 100000000000"));
    assert_eq!(shop.trail(id).await, ["created", "pending", "credited"]);
    assert_eq!(shop.told().await, ["payment_credited"]);
    let mut states = Vec::new();
    while states.last() != Some(&OrderState::Credited) {
        if let Live::PaymentState { state, .. } = &*live.next().await.unwrap() {
            states.push(*state);
        }
    }
    assert_eq!(states, [OrderState::Pending, OrderState::Credited], "the page changes by itself");
    let order = shop.pay.view(&budi.customer, id, true).await.unwrap();
    assert_eq!((order.state, order.arrived(), order.checkout_url()), (OrderState::Credited, Some(100_000), None));
    shop.is_sound().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn par_218_sixty_four_callbacks_and_the_job_on_two_servers_credit_once() {
    let shop = Shop::new().await;
    let other = shop.second().await;
    let budi = shop.customer("budi").await;
    let id = shop.waiting(&budi).await;
    shop.later(3 * MINUTE);
    shop.tills.tripay.pay(id.as_str());
    let callback = shop.tills.tripay.callback(id.as_str());
    let here = callback.clone().to(&shop.webhook("tripay"));
    let there = callback.to(&other.webhook("tripay"));
    let polls = join_all([shop.pay.poll_due(), other.pay.poll_due(), shop.pay.poll_due()]);
    let looks = join_all((0..8).map(|_| other.pay.view(&budi.customer, id, true)));
    let ((here, there), _) = join(join(here.send_at_once(32), there.send_at_once(32)), join(polls, looks)).await;
    for reply in here.into_iter().chain(there) {
        assert_eq!((reply.status, reply.body.as_str()), (200, r#"{"success":true}"#));
    }
    assert_eq!((shop.balance(&budi).await, shop.count("ledger").await), (100_000, 1));
    assert_eq!(shop.told().await, ["payment_credited"], "one notice");
    assert_eq!(shop.trail(id).await.last().map(String::as_str), Some("credited"));
    shop.is_sound().await;
}

#[tokio::test]
async fn what_is_credited_is_not_asked_about_again_for_every_repeated_callback() {
    let shop = Shop::new().await;
    let budi = shop.customer("budi").await;
    let id = shop.waiting(&budi).await;
    shop.paid(id).await;
    let asked = shop.tills.tripay.seen().len();
    for _ in 0..5 {
        assert_eq!(shop.paid(id).await.body, r#"{"success":true}"#);
    }
    assert_eq!(shop.tills.tripay.seen().len(), asked);
    assert_eq!(shop.one::<i64>("SELECT count(*) FROM order_payloads WHERE kind = 'callback'").await, 1);
}

#[tokio::test]
async fn par_217_another_amount_goes_to_an_operator_and_both_sides_are_told() {
    let shop = Shop::new().await;
    let budi = shop.customer("budi").await;
    for (field, value) in [("amount", json!(99_999)), ("amount", json!("100000.01")), ("amount", json!(null))] {
        let id = shop.start(&budi, bank(100_000)).await.unwrap().id;
        shop.tills.tripay.reads_as(id.as_str(), move |data| data[field] = value.clone());
        assert_eq!(shop.paid(id).await.body, r#"{"success":true}"#);
        assert_eq!(
            (shop.state(id).await.as_str(), shop.text(id, "review_reason").await.as_str()),
            ("needs_review", "amount_mismatch")
        );
        assert_eq!(shop.told().await, ["payment_problem", "order_review"]);
        assert_eq!(shop.paid(id).await.body, r#"{"success":true}"#, "it stays there");
        assert_eq!(shop.state(id).await, "needs_review");
    }
    assert_eq!(shop.balance(&budi).await, 0);

    // The customer pays Tripay's fee: the amount may include it, but only exactly.
    let id = shop.waiting(&budi).await;
    shop.tills.tripay.reads_as(id.as_str(), |data| {
        (data["amount"], data["fee_customer"]) = (104_000.into(), 4_000.into());
    });
    shop.paid(id).await;
    assert_eq!((shop.state(id).await.as_str(), shop.balance(&budi).await), ("credited", 100_000));
    shop.is_sound().await;
}

#[tokio::test]
async fn par_216_an_answer_about_another_payment_is_noted_and_ignored() {
    let shop = Shop::new().await;
    let budi = shop.customer("budi").await;
    let id = shop.waiting(&budi).await;
    for (field, value) in [("merchant_ref", "TU-20261223-222222"), ("reference", "T-OTHER"), ("reference", "")] {
        shop.tills.tripay.reads_as(id.as_str(), move |data| data[field] = value.into());
        shop.paid(id).await;
        assert_eq!((shop.state(id).await.as_str(), shop.balance(&budi).await), ("pending", 0), "{field}: {value}");
    }
    let sql = "SELECT count(*) FROM order_events WHERE note LIKE 'Ignored%'";
    assert_eq!(shop.one::<i64>(sql).await, 1, "said once, however often it happens");
}

#[tokio::test]
async fn par_209_late_money_is_credited_after_every_side_exit() {
    let shop = Shop::new().await;
    let budi = shop.customer("budi").await;
    let mut credit = 0;
    for exit in ["expired", "cancelled", "failed"] {
        let id = shop.waiting(&budi).await;
        match exit {
            "expired" => {
                shop.later(66 * MINUTE);
                assert_eq!(shop.pay.poll_due().await.expired, 1);
            }
            "cancelled" => drop(shop.pay.cancel(&budi.customer, id).await.unwrap()),
            _ => {
                shop.tills.tripay.set(id.as_str(), PayState::Failed);
                shop.notify(shop.tills.tripay.callback(id.as_str()), "tripay").await;
            }
        }
        assert_eq!(shop.state(id).await, exit);
        shop.later(HOUR);
        shop.paid(id).await;
        credit += 100_000;
        assert_eq!((shop.state(id).await.as_str(), shop.balance(&budi).await), ("credited", credit), "{exit}");
    }
    shop.is_sound().await;
}

// PAR-210, PAR-132
#[tokio::test]
async fn par_210_a_closed_order_stays_closed_and_raises_one_alert() {
    let shop = Shop::new().await;
    let budi = shop.customer("budi").await;
    let ayu = shop.operator("ayu", Role::Owner).await;
    let id = shop.waiting(&budi).await;
    shop.later(66 * MINUTE);
    shop.pay.poll_due().await;
    let close = blance_pay::Decision::Close { linked: None };
    shop.pay.decide(id, close, "paid back at the bank", &ayu.visit, None, "form-0001").await.unwrap();
    for _ in 0..3 {
        shop.paid(id).await;
    }
    assert_eq!((shop.state(id).await.as_str(), shop.balance(&budi).await), ("closed", 0));
    assert!(shop.text(id, "alert").await.starts_with("Money arrived for a payment that an operator had closed."));
    assert_eq!(shop.told().await, ["order_alert"]);
    // Cleared once, the same cause does not come back (PAR-221).
    shop.pay.clear_alert(id, "settled by phone", &ayu.visit).await.unwrap();
    shop.paid(id).await;
    assert_eq!((shop.text(id, "alert").await.as_str(), shop.told().await.len()), ("", 0));
    assert_eq!(crate::common::code(shop.pay.clear_alert(id, "again", &ayu.visit).await), Code::NoAlert);
    assert_eq!(crate::common::code(shop.pay.clear_alert(id, "x", &ayu.visit).await), Code::NoteRequired);
}

#[tokio::test]
async fn par_220_a_refund_is_only_reported_and_only_once() {
    let shop = Shop::new().await;
    let budi = shop.customer("budi").await;
    let id = shop.waiting(&budi).await;
    shop.paid(id).await;
    shop.told().await;
    shop.tills.tripay.set(id.as_str(), PayState::Refunded);
    for _ in 0..3 {
        assert_eq!(shop.notify(shop.tills.tripay.callback(id.as_str()), "tripay").await.body, r#"{"success":true}"#);
    }
    assert_eq!((shop.state(id).await.as_str(), shop.balance(&budi).await), ("credited", 100_000));
    assert!(shop.text(id, "alert").await.contains("paid back"));
    assert_eq!(shop.told().await, ["order_alert"]);
}

#[tokio::test]
async fn payments_7_frozen_and_closing_accounts_get_their_money_and_erased_ones_do_not() {
    let shop = Shop::new().await;
    let budi = shop.customer("budi").await;
    let mut ids = Vec::new();
    for _ in 0..3 {
        ids.push(shop.waiting(&budi).await);
    }
    for (id, state, end) in
        [(ids[0], "frozen", "credited"), (ids[1], "closing", "credited"), (ids[2], "erased", "needs_review")]
    {
        shop.sql(format!("UPDATE users SET state = '{state}'")).await;
        shop.paid(id).await;
        assert_eq!(shop.state(id).await, end, "{state}");
    }
    assert_eq!(
        (shop.text(ids[2], "review_reason").await.as_str(), shop.balance(&budi).await),
        ("account_erased", 200_000)
    );
    let ayu = shop.operator("ayu", Role::Owner).await;
    let decide = |decision, form: &'static str| {
        shop.pay.decide(ids[2], decision, "erased last week", &ayu.visit, Some(ayu.step_up()), form)
    };
    assert_eq!(crate::common::code(decide(blance_pay::Decision::Whole, "f1").await), Code::AccountErased);
    let closed = decide(blance_pay::Decision::Close { linked: None }, "f2").await.unwrap();
    assert_eq!(closed.state, OrderState::Closed);
}

#[tokio::test]
async fn payments_7_a_balance_that_would_be_too_large_waits_for_an_operator() {
    let shop = Shop::new().await;
    let most = blance_money::Micros::rupiah(999_950_000);
    let budi = shop.customer_with("budi", |new| new.credit = most).await;
    let id = shop.waiting(&budi).await;
    shop.paid(id).await;
    assert_eq!(
        (shop.state(id).await.as_str(), shop.text(id, "review_reason").await.as_str()),
        ("needs_review", "balance_limit")
    );
    assert_eq!(shop.balance(&budi).await, 999_950_000);
    shop.is_sound().await;
}

#[tokio::test]
async fn money_3_5_a_ledger_that_says_something_else_stops_the_credit_and_tells_everybody() {
    let shop = Shop::new().await;
    let (budi, sari) = (shop.customer("budi").await, shop.customer("sari").await);
    let id = shop.waiting(&budi).await;
    let user = sari.user;
    shop.write(move |tx| {
        use blance_store::ledger::{Credit, CreditFrom, credit};
        let (from, amount) = (CreditFrom::Topup(id), blance_money::Micros::rupiah(100_000));
        credit(tx, &Credit { user, from, amount, actor: "a mistake".to_owned() })
            .map_err(|_| blance_store::StoreError::Refused("the credit"))
    })
    .await;
    shop.paid(id).await;
    assert_eq!(
        (shop.state(id).await.as_str(), shop.text(id, "review_reason").await.as_str()),
        ("needs_review", "ledger_conflict")
    );
    assert_eq!(shop.balance(&budi).await, 0);
    assert!(shop.told().await.contains(&"oddity"));
}

#[tokio::test]
async fn par_222_one_question_at_a_time_for_an_order_and_a_late_waiting_undoes_nothing() {
    let shop = Shop::new().await;
    let other = shop.second().await;
    let budi = shop.customer("budi").await;
    let id = shop.waiting(&budi).await;
    // This server asks, and the answer "not paid yet" is on its way for a long time.
    let gate = Gate::new();
    shop.tills.tripay.fault(Operation::Read, Fault::Hold(gate.clone()));
    let (pay, customer) = (shop.pay.clone(), budi.customer.clone());
    let look = tokio::spawn(async move { pay.view(&customer, id, true).await });
    gate.reached().await;
    // Only the first question is held up, so a second one would be answered at once: the provider must not have seen any.
    let asked = shop.tills.tripay.seen().len();
    let second = shop.pay.view(&budi.customer, id, true).await.unwrap();
    assert_eq!(
        (second.state, shop.tills.tripay.seen().len()),
        (OrderState::Pending, asked),
        "nobody asks at the same time"
    );
    // The other server hears of the money and credits it.
    other.paid(id).await;
    assert_eq!(shop.state(id).await, "credited");
    gate.open();
    assert_eq!(look.await.unwrap().unwrap().state, OrderState::Credited);
    assert_eq!(shop.balance(&budi).await, 100_000);
    shop.is_sound().await;
}

#[tokio::test]
async fn a_strange_answer_of_the_provider_changes_nothing() {
    let shop = Shop::new().await;
    let budi = shop.customer("budi").await;
    let id = shop.waiting(&budi).await;
    shop.tills.tripay.reads_as(id.as_str(), |data| data["status"] = "SETTLING".into());
    shop.paid(id).await;
    assert_eq!(
        (shop.state(id).await.as_str(), shop.text(id, "provider_state").await.as_str()),
        ("pending", "SETTLING")
    );
    shop.tills.tripay.fault(Operation::Read, Fault::Status(200, r#"{"success":true}"#.to_owned()));
    assert_eq!(shop.paid(id).await.body, r#"{"success":false,"message":"Try again later"}"#);
    shop.tills.tripay.fault(Operation::Read, Fault::Status(200, "x".repeat((2 << 20) + 1)));
    assert_eq!(shop.paid(id).await.body, r#"{"success":false,"message":"Try again later"}"#);
    assert!(shop.text(id, "last_error").await.contains("more than 2 MB"));
}

#[tokio::test]
async fn after_credit_a_provider_that_takes_its_paid_back_raises_an_alert() {
    let mut silent = Vec::new();
    for state in [PayState::Failed, PayState::Expired, PayState::Waiting] {
        let shop = Shop::new().await;
        let budi = shop.customer("budi").await;
        let rina = shop.operator("rina", Role::Staff).await;
        let id = shop.waiting(&budi).await;
        shop.paid(id).await;
        shop.told().await;
        shop.tills.tripay.set(id.as_str(), state);
        shop.notify(shop.tills.tripay.callback(id.as_str()), "tripay").await;
        let outcome = shop.pay.recheck(id, &rina.visit).await.unwrap();
        if shop.text(id, "alert").await.is_empty() && !shop.told().await.contains(&"order_alert") {
            silent.push(format!("{state:?}: {outcome:?}, balance {}", shop.balance(&budi).await));
        }
    }
    assert!(silent.is_empty(), "nobody was told: {silent:?}");
}
