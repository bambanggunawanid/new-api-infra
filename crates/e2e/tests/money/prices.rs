//! What a request costs, to the last micro-rupiah (E11).

use std::time::{Duration, Instant};

use blance_e2e::{Caller, PATIENCE, Stack, messages, streamed, with};
use blance_money::{Micros, Usage};
use blance_testkit::{Answer, Gate, eventually};
use serde_json::json;

use crate::{MESSAGES, RP, somebody};

/// A price for a model from now on.
async fn price(stack: &Stack, columns: &str, values: &str) {
    let sql = format!(
        "INSERT INTO prices (model_id, starts_at, created_at, created_by, {columns})
         SELECT id, {now}, {now}, 'operator:test', {values} FROM models WHERE slug = 'small-1'",
        now = stack.now().get()
    );
    stack.db.sql(sql).await;
}

/// The cost of a request for which the provider reports this.
async fn cost(stack: &Stack, caller: &Caller, usage: Usage) -> Micros {
    stack.outside.model.next(Answer::text("satu").usage(usage));
    let body = with(messages("halo"), "cache_control", json!({"type": "ephemeral", "ttl": "1h"}));
    let told = caller.ask(MESSAGES, &body).await;
    assert_eq!(told.status, 200, "{}", told.text);
    stack.row(told.id()).await.cost
}

const ONE: Usage = Usage { input: 1, write_5m: 0, write_1h: 0, read: 0, output: 1, thinking: 0 };

#[tokio::test]
async fn e11_a_running_request_keeps_its_price_and_the_new_one_counts_within_a_second() {
    let stack = Stack::start().await;
    let caller = stack.caller(&somebody(&stack, "rina", 1_000_000, 900_000).await);
    let gate = Gate::new();
    let usage = Usage { input: 25, output: 50, ..Usage::default() };
    stack.outside.model.next(Answer::text("satu dua").usage(usage).gate_after(3, &gate));
    let answer = caller.post(MESSAGES, &streamed(messages("halo"))).send().await.unwrap();
    gate.reached().await;
    price(&stack, "input, output, write_5m, write_1h, read", "7000000, 9000000, 7000000, 7000000, 7000000").await;
    let begin = Instant::now();
    eventually(PATIENCE, || async { cost(&stack, &caller, ONE).await == RP(16) }).await;
    assert!(begin.elapsed() < Duration::from_secs(10), "{:?}", begin.elapsed());
    gate.open();
    let id = blance_e2e::id_of(&answer);
    assert!(answer.text().await.unwrap().contains("message_stop"));
    assert_eq!(stack.row(id).await.cost, RP(75), "the price of the moment in which it was reserved");
    stack.is_clean().await;
}

#[tokio::test]
async fn e11_caches_long_prompts_and_prices_for_a_request_cost_exactly_what_the_table_says() {
    let stack = Stack::start().await;
    let caller = stack.caller(&somebody(&stack, "rina", 100_000_000, 90_000_000).await);
    price(
        &stack,
        "input, output, write_5m, write_1h, read, long_over, long_input, long_output, long_write_5m, long_write_1h, long_read",
        "92130, 460650, 115163, 184260, 9213, 100000, 184260, 690975, 230325, 368520, 18426",
    )
    .await;
    eventually(PATIENCE, || async { cost(&stack, &caller, ONE).await == Micros::new(92_130 + 460_650) }).await;
    let usage =
        |input, write_5m, write_1h, read, output| Usage { input, write_5m, write_1h, read, output, thinking: 0 };
    // Written out by hand: tokens × price, no rounding anywhere.
    for (parts, golden) in [
        (usage(1, 0, 0, 0, 0), 92_130),
        (usage(100, 10, 5, 1_000, 7), 9_213_000 + 1_151_630 + 921_300 + 9_213_000 + 3_224_550),
        // Exactly at the step it is still short.
        (usage(0, 0, 0, 100_000, 1), 921_300_000 + 460_650),
        // One more, and everything has the long price.
        (usage(1, 0, 0, 100_000, 1), 184_260 + 1_842_600_000 + 690_975),
        (usage(50_000, 50_001, 0, 0, 90), 9_213_000_000 + 11_516_480_325 + 62_187_750),
    ] {
        assert_eq!(cost(&stack, &caller, parts).await, Micros::new(golden), "{parts:?}");
    }
    // One price for a request, whatever it used.
    price(&stack, "unit, per_request, write_5m, write_1h, read", "'request', 652000000, 0, 0, 0").await;
    eventually(PATIENCE, || async { cost(&stack, &caller, ONE).await == RP(652) }).await;
    assert_eq!(cost(&stack, &caller, usage(90_000, 0, 0, 0, 90)).await, RP(652));
    stack.is_clean().await;
}
