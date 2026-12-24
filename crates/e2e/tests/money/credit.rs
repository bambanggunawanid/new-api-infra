//! Too little credit: who gets in, with which limit, and what the others hear (E05, E08, E09).

use std::time::Duration;

use blance_e2e::{Caller, PATIENCE, Plan, Slot, Stack, Told, chat, messages, streamed, with};
use blance_money::{Micros, Usage};
use blance_shapes::CapPeriod;
use blance_store::ledger;
use blance_testkit::{Answer, Gate, eventually};
use serde_json::json;

use crate::{MESSAGES, RP, somebody};

/// 64 requests at once while no answer comes. Returns how many were let in; all of those end well, and the others hear why.
async fn rush(stack: &Stack, caller: &Caller, code: &str) -> usize {
    let gate = Gate::new();
    stack.outside.model.always(Answer::text("satu").status_at(&gate));
    let sent: Vec<_> = (0..64).map(|_| tokio::spawn(caller.post(MESSAGES, &messages("halo")).send())).collect();
    // Everybody either has an answer or waits at the provider.
    let has_settled = || async { sent.iter().filter(|one| one.is_finished()).count() + gate.arrived() == 64 };
    eventually(PATIENCE, has_settled).await;
    let held = stack.db.one::<i64>("SELECT count(*) FROM holds").await;
    assert_eq!(usize::try_from(held).unwrap(), gate.arrived());
    gate.open();
    let mut passed = 0;
    for one in sent {
        let told = Told::read(one.await.unwrap().unwrap()).await;
        if told.status == 200 {
            passed += 1;
        } else {
            assert_eq!(told.refusal(), (429, code.to_owned()), "{}", told.text);
            assert_eq!((told.header("retry-after"), told.header("x-should-retry")), (Some("10"), Some("true")));
        }
    }
    stack.is_clean().await;
    passed
}

#[tokio::test]
async fn e05_of_64_parallel_requests_3_fit_on_the_key_and_5_on_the_balance() {
    let stack = Plan::default().prepare().await;
    stack.set("limits.running", json!(100)).await;
    stack.start_again(Slot::Blue).await;
    let rich = stack.caller(&somebody(&stack, "rina", 1_000_000, 900_000).await);
    let first = rich.ask(MESSAGES, &messages("halo")).await;
    let hold = stack.row(first.id()).await.hold_first;

    // The key has room for three, the balance for hundreds.
    let (row, cap) = (rich.key.row, RP(30 + 10) + Micros::new(hold.get() * 3));
    stack.db.write(move |tx| ledger::set_cap(tx, row, cap, CapPeriod::Total, tx.now())).await;
    assert_eq!(rush(&stack, &rich, "credit_reserved").await, 3);

    // The balance has room for five, the key for hundreds.
    let ben = stack.customer_with_credit("ben", 0).await;
    stack.db.credit(ben.buyer.user, Micros::new(hold.get() * 5) + RP(10)).await;
    let poor = stack.caller(&stack.db.key_with(&ben.buyer, |key| key.cap = RP(900_000)).await);
    assert_eq!(rush(&stack, &poor, "credit_reserved").await, 5);
    assert_eq!(stack.db.one::<i64>("SELECT count(*) FROM wallets WHERE balance < 0 OR held <> 0").await, 0);
    assert_eq!(stack.db.one::<i64>("SELECT count(*) FROM api_keys WHERE spent > cap OR held <> 0").await, 0);
}

#[tokio::test]
async fn e08_too_little_for_the_limit_lowers_it_says_so_and_never_sells_a_second_cut_answer() {
    let stack = Stack::start().await;
    let poor = stack.caller(&somebody(&stack, "ben", 61_200, 900_000).await);
    let model = &stack.outside.model;
    let body = with(messages("halo"), "max_tokens", 64_000);
    model.next(Answer::long(64_000));
    let told = poor.ask(MESSAGES, &streamed(body.clone())).await;
    assert_eq!(told.status, 200, "{}", told.text);
    let row = stack.row(told.id()).await;
    let limit = row.limit_sent.unwrap();
    assert!((4_096..64_000).contains(&limit), "a third of what the money pays for: {limit}");
    assert_eq!(row.limit_asked, Some(64_000));
    assert_eq!(told.header("x-blance-max-tokens"), Some(limit.to_string().as_str()));
    assert_eq!(model.last().json()["max_tokens"], limit, "what was reserved is what is sent");
    assert!(told.text.contains(r#""stop_reason":"max_tokens""#), "the answer was cut");

    // A coding tool asks for the rest at once, three times. No further answer is sold.
    let calls = model.paid_calls();
    for _ in 0..3 {
        let told = poor.ask(MESSAGES, &body).await;
        assert_eq!(told.refusal(), (402, "credit_balance_exhausted".to_owned()), "{}", told.text);
        assert!(told.message().starts_with("Your last answer was cut at "), "{}", told.message());
        assert_eq!(told.header("x-should-retry"), Some("false"), "so the SDKs ask only once");
    }
    assert_eq!(model.paid_calls(), calls);
    stack.is_clean().await;
}

#[tokio::test]
async fn e08_below_the_smallest_useful_answer_it_is_402_in_the_words_of_each_format() {
    let stack = Stack::start().await;
    let caller = stack.caller(&somebody(&stack, "rina", 100_000, 3_000).await);
    let native = caller.ask(MESSAGES, &with(messages("halo"), "max_tokens", 32_000)).await;
    let limit = with(chat("halo"), "max_completion_tokens", 32_000);
    let other = caller.ask("/v1/chat/completions", &limit).await;
    for (told, kind) in [(native, "billing_error"), (other, "insufficient_quota")] {
        assert_eq!(told.refusal(), (402, "api_key_spend_limit_exceeded".to_owned()), "{}", told.text);
        assert_eq!((told.json()["error"]["type"].as_str(), told.header("x-should-retry")), (Some(kind), Some("false")));
        let text = told.message();
        assert!(text.starts_with("This key has Rp 3.000 left") && text.contains("ask for at most"), "{text}");
    }
    assert_eq!(stack.outside.model.paid_calls(), 0);
    let told_later = "SELECT coalesce(sum(count), 0) FROM refusals WHERE code = 'api_key_spend_limit_exceeded'";
    eventually(PATIENCE, || async { stack.db.one::<i64>(told_later).await == 2 }).await;
}

#[tokio::test]
async fn e08_credit_that_another_request_holds_is_429_and_the_next_try_passes() {
    let stack = Stack::start().await;
    let caller = stack.caller(&somebody(&stack, "rina", 100_000, 1_900).await);
    let gate = Gate::new();
    stack.outside.model.next(Answer::text("satu").status_at(&gate));
    let first = tokio::spawn(caller.post(MESSAGES, &messages("halo")).send());
    gate.reached().await;
    for (attempt, wait) in [(None, "10"), (Some("0"), "2"), (Some("1"), "15"), (Some("2"), "45")] {
        let request = caller.post(MESSAGES, &messages("halo"));
        let request = attempt.into_iter().fold(request, |request, at| request.header("x-stainless-retry-count", at));
        let told = Told::read(request.send().await.unwrap()).await;
        assert_eq!(told.refusal(), (429, "credit_reserved".to_owned()));
        assert_eq!((told.header("retry-after"), told.header("x-should-retry")), (Some(wait), Some("true")));
    }
    gate.open();
    assert_eq!(first.await.unwrap().unwrap().status(), 200);
    stack.is_clean().await;
    assert_eq!(caller.ask(MESSAGES, &messages("halo")).await.status, 200);
}

#[tokio::test]
async fn e09_a_cost_above_the_hold_is_paid_as_far_as_the_key_goes_and_the_next_request_is_counted_first() {
    let stack = Plan::default().prepare().await;
    stack.set("alert.absorbed_idr_day", json!(1_000)).await;
    stack.start_again(Slot::Blue).await;
    let rina = stack.customer("rina").await;
    let key = stack.db.key_with(&rina.buyer, |key| key.cap = RP(5_000)).await;
    let caller = stack.caller(&key);
    let huge = Usage { input: 50_000, output: 1, ..Usage::default() };
    stack.outside.model.next(Answer::text("satu").usage(huge));
    let told = caller.ask(MESSAGES, &messages("halo")).await;
    assert_eq!(told.status, 200, "the answer is complete");
    let row = stack.row(told.id()).await;
    assert!(row.hold_first < RP(5_000), "{row:?}");
    assert_eq!((row.cost, row.hold_last, row.absorbed), (RP(5_000), RP(5_000), RP(45_001)), "the rest is ours");
    assert_eq!(stack.db.one::<Micros>("SELECT balance FROM wallets").await, RP(95_000));
    // The operators hear of the loss.
    let heard = "SELECT count(*) FROM outbox WHERE kind = 'loss_high'";
    eventually(PATIENCE, || async {
        stack.advance(Duration::from_secs(61)).await;
        stack.db.one::<i64>(heard).await == 1
    })
    .await;

    // From now on the provider counts every request of this account before anything is held.
    assert_eq!(stack.db.one::<i64>("SELECT strict_bound FROM wallets").await, 1);
    let other = stack.caller(&stack.db.key(&rina.buyer).await);
    stack.outside.model.forget();
    assert_eq!(other.ask(MESSAGES, &messages("halo")).await.status, 200);
    let paths: Vec<String> = stack.outside.model.seen().iter().map(|call| call.path.clone()).collect();
    assert_eq!(paths, ["/v1/messages/count_tokens", MESSAGES]);

    // In a stream the size is known at the start: when it does not fit, nothing is delivered and nothing is charged.
    let small = stack.caller(&stack.db.key_with(&rina.buyer, |key| key.cap = RP(5_000)).await);
    stack.outside.model.next(Answer::text("satu").usage(huge));
    let told = small.ask(MESSAGES, &streamed(messages("halo"))).await;
    assert_eq!(told.refusal(), (402, "input_larger_than_reserved".to_owned()), "{}", told.text);
    let row = stack.row(told.id()).await;
    assert_eq!((row.state.as_str(), row.cost, row.absorbed), ("stopped", RP(0), RP(50_000)));
    stack.is_clean().await;
}
