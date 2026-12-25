//! What is held while an answer runs. The first bound is generous, so it is lowered as soon as something better is known,
//! and never so far that the provider's bill could be larger than what the customer still pays (10-money.md 3.3).

use std::time::Duration;

use blance_money::{Micros, Usage};
use blance_shapes::CapPeriod;
use blance_store::ledger;
use blance_testkit::{Answer, Endpoint, Gate, TestKey, eventually};
use serde_json::{Value, json};

use crate::world::{
    PATIENCE, RP, Shop, Told, chat, events_before_text, id_of, message, read_until, responses, streamed,
};

/// A request with 150.000 bytes of something that is billed as input and is not text of the conversation. The provider
/// counts 50.000 tokens for each.
fn heavy() -> [(&'static str, &'static str, Value); 3] {
    let words = "Reads one row of the table. ".repeat(150_000 / 28);
    let mut tools = chat("m-1", "halo");
    let function = json!({"name": "a", "description": words, "parameters": {"type": "object"}});
    tools["tools"] = json!([{"type": "function", "function": function}]);
    let mut arguments = chat("m-1", "halo");
    let call = json!({"id": "1", "type": "function", "function": {"name": "a", "arguments": words}});
    arguments["messages"] = json!([
        {"role": "assistant", "tool_calls": [call]},
        {"role": "tool", "tool_call_id": "1", "content": "ok"},
    ]);
    let mut sealed = responses("m-1", "");
    sealed["input"] = json!([
        {"type": "reasoning", "id": "rs_1", "summary": [], "encrypted_content": "A".repeat(150_000)},
        {"role": "user", "content": "halo"},
    ]);
    [
        ("tools", "/v1/chat/completions", tools),
        ("arguments", "/v1/chat/completions", arguments),
        ("sealed thinking", "/v1/responses", sealed),
    ]
}

/// Starts requests as long as they are admitted, each when the one before has said its first word and holds at most
/// `held`, and then lets all of them end. Returns how many ran.
async fn pile_up(shop: &Shop, key: &TestKey, (path, body): (&str, &Value), tokens: u64, held: Micros) -> usize {
    let gate = Gate::new();
    let word = events_before_text(path) + 1;
    shop.maker.always(Answer::text("satu dua").usage(used(tokens)).gate_after(word, &gate));
    let mut running = Vec::new();
    loop {
        let mut answer = shop.world.post(path, key, &streamed(body.clone())).send().await.unwrap();
        if answer.status() != 200 {
            let told = Told::read(answer).await;
            assert!([402, 429].contains(&told.status), "{}", told.text);
            break;
        }
        read_until(&mut answer, &mut String::new(), "satu").await;
        // The hold is lowered beside the stream. The next request must not find the generous one by luck.
        let now = format!("SELECT hold_last FROM requests WHERE public_id = '{}'", id_of(&answer));
        eventually(PATIENCE, async || shop.world.db.one::<Micros>(now.clone()).await <= held).await;
        running.push(answer);
        assert!(running.len() < 12);
    }
    gate.open();
    let count = running.len();
    for answer in running {
        assert_eq!(Told::read(answer).await.status, 200);
    }
    shop.world.is_clean().await;
    count
}

fn used(input: u64) -> Usage {
    Usage { input, output: 2, ..Usage::default() }
}

async fn absorbed(shop: &Shop) -> Micros {
    shop.world.db.one("SELECT coalesce(sum(absorbed), 0) FROM requests").await
}

#[tokio::test]
async fn money_3_3_the_lowered_hold_covers_tools_arguments_and_sealed_thinking() {
    for (what, path, body) in heavy() {
        let shop = Shop::openai().await;
        shop.maker.when(|ask| (ask.endpoint == Endpoint::CountInput).then(|| Answer::count(50_000)));
        // Half a token for every byte is held once an answer has begun, so a second one can begin beside it. A third only
        // where the provider has a counter.
        let key = shop.world.db.key_with(&shop.buyer, |key| key.cap = RP(235_000)).await;
        let count = pile_up(&shop, &key, (path, &body), 50_000, RP(80_000)).await;
        assert_eq!((count, absorbed(&shop).await), (if path == "/v1/responses" { 3 } else { 2 }, RP(0)), "{what}");
        let cost = i64::try_from(count).unwrap() * 50_002;
        assert_eq!(shop.world.db.one::<Micros>("SELECT sum(cost) FROM requests").await, RP(cost), "{what}");
    }
}

#[tokio::test]
async fn relay_5_4_an_account_that_was_underestimated_keeps_its_bound_until_somebody_counts() {
    let shop = Shop::openai().await;
    // One token for nearly every byte, as in columns of numbers: half of that is not enough.
    let dense = ("/v1/chat/completions", &chat("m-1", &"7 ".repeat(75_000)));
    let key = shop.world.db.key_with(&shop.buyer, |key| key.cap = RP(230_000)).await;
    pile_up(&shop, &key, dense, 145_000, RP(80_000)).await;
    let first = absorbed(&shop).await;
    assert!(first > RP(0), "nobody could know it the first time");
    assert_eq!(shop.world.db.one::<i64>("SELECT strict_bound FROM wallets WHERE user_id = 1").await, 1);
    let key = shop.world.db.key_with(&shop.buyer, |key| key.cap = RP(230_000)).await;
    assert_eq!(pile_up(&shop, &key, dense, 145_000, RP(160_000)).await, 1);
    assert_eq!(absorbed(&shop).await, first, "and it happens only once");
    let lowered = format!("SELECT count(*) FROM requests WHERE hold_last < hold_first AND key_id = {}", key.row.0);
    assert_eq!(shop.world.db.one::<i64>(lowered).await, 0);
}

#[tokio::test]
async fn e10_a_request_over_midnight_is_paid_by_a_customer_who_has_the_credit() {
    let shop = Shop::openai().await;
    let key = shop.world.db.key_with(&shop.buyer, |key| (key.cap, key.period) = (RP(800_000), CapPeriod::Day)).await;
    // It is 14:00 in Jakarta. One minute before midnight a request begins, one minute after it the next one.
    shop.world.db.later(Duration::from_secs(10 * 3_600 - 60));
    let gate = Gate::new();
    let [(_, path, body), ..] = heavy();
    shop.maker.next(Answer::text("satu dua").usage(used(50_000)).gate_after(2, &gate));
    let mut answer = shop.world.post(path, &key, &streamed(body)).send().await.unwrap();
    read_until(&mut answer, &mut String::new(), "satu").await;
    let id = id_of(&answer);
    is_lowered(&shop, id).await;
    shop.world.db.later(Duration::from_secs(120));
    assert_eq!(shop.ask_with(&key, path, &chat("m-1", "halo")).await.status, 200);
    // The hold belongs to yesterday and is never raised, so it had to be enough.
    gate.open();
    Told::read(answer).await;
    let row = shop.world.row(id).await;
    assert_eq!((row.sums(), row.absorbed), (("ok", 50_000, 2, 50_002), RP(0)));
    shop.world.is_clean().await;
}

#[tokio::test]
async fn money_3_2_a_model_that_writes_its_cache_unasked_is_held_at_the_price_of_writing() {
    let shop = Shop::openai().await;
    let new = shop.world.db.model_with("m-2", shop.provider, |new| {
        new.features.push("auto_cache".to_owned());
        (new.rates.write_5m, new.rates.write_1h) = (2_000_000, 4_000_000);
    });
    new.await;
    let mut held = Vec::new();
    for model in ["m-1", "m-2"] {
        let told = shop.ask("/v1/chat/completions", &chat(model, "halo")).await;
        // Without the 100 tokens of output, which cost the same.
        held.push(shop.world.row(told.id).await.hold_first.whole_rupiah() - 100);
    }
    assert_eq!(held[1], held[0] * 2);
}

/// Waits until the generous hold of the beginning has been lowered.
async fn is_lowered(shop: &Shop, id: blance_common::Id<blance_common::Req>) {
    let sql = format!("SELECT hold_last < hold_first FROM requests WHERE public_id = '{id}'");
    eventually(PATIENCE, async || shop.world.db.one::<bool>(sql.clone()).await).await;
}

#[tokio::test]
async fn money_3_4_a_change_of_the_key_in_the_middle_of_an_answer_is_no_discount() {
    for (shop, path, body, input) in [
        (Shop::open().await, "/v1/messages", message("m-1", "halo"), 25),
        (Shop::openai().await, "/v1/chat/completions", heavy()[0].2.clone(), 50_000),
    ] {
        for change in ["cap", "period", "paused"] {
            let key = shop.world.db.key_with(&shop.buyer, |key| key.cap = RP(200_000)).await;
            let gate = Gate::new();
            let word = events_before_text(path) + 1;
            shop.maker.next(Answer::text("satu dua").usage(used(input)).gate_after(word, &gate));
            let mut answer = shop.world.post(path, &key, &streamed(body.clone())).send().await.unwrap();
            read_until(&mut answer, &mut String::new(), "satu").await;
            let (id, row) = (id_of(&answer), key.row);
            is_lowered(&shop, id).await;
            shop.world
                .db
                .write(move |tx| {
                    match change {
                        "cap" => _ = ledger::set_cap(tx, row, RP(1), CapPeriod::Total, tx.now())?,
                        "period" => _ = ledger::set_cap(tx, row, RP(1), CapPeriod::Day, tx.now())?,
                        _ => _ = tx.execute("UPDATE api_keys SET state = 'paused' WHERE id = ?1", [row])?,
                    }
                    Ok(())
                })
                .await;
            gate.open();
            assert!(Told::read(answer).await.text.contains("dua"), "the answer that has begun is given whole");
            let row = shop.world.row(id).await;
            let input = i64::try_from(input).unwrap();
            assert_eq!((row.sums(), row.absorbed), (("ok", input, 2, input + 2), RP(0)), "{path} {change}");
            shop.world.is_clean().await;
        }
    }
}

#[tokio::test]
async fn e09_a_larger_input_raises_the_hold_when_there_is_room() {
    let shop = Shop::open().await;
    let gate = Gate::new();
    let usage = Usage { input: 50_000, output: 2, ..Usage::default() };
    shop.maker.next(Answer::text("satu dua").usage(usage).gate_after(2, &gate));
    let answer = shop.post("/v1/messages", &streamed(message("m-1", "halo"))).send().await.unwrap();
    let id = id_of(&answer);
    gate.reached().await;
    let held = format!("SELECT hold_last FROM requests WHERE public_id = '{id}'");
    assert_eq!(shop.world.db.one::<Micros>(held).await, RP(50_100), "real input and the limit");
    gate.open();
    assert_eq!(Told::read(answer).await.status, 200);
    let row = shop.world.row(id).await;
    assert_eq!((row.sums(), row.absorbed), (("ok", 50_000, 2, 50_002), RP(0)));
}

#[tokio::test]
async fn money_3_3_the_generous_hold_shrinks_when_the_answer_begins() {
    let shop = Shop::open().await;
    let long = "kata ".repeat(4_000);
    // Anthropic's format says at once how much input it was.
    let gate = Gate::new();
    shop.maker.next(Answer::text("satu dua").gate_after(2, &gate));
    let answer = shop.post("/v1/messages", &streamed(message("m-1", &long))).send().await.unwrap();
    let held = format!("SELECT hold_last FROM requests WHERE public_id = '{}'", id_of(&answer));
    eventually(PATIENCE, async || shop.world.db.one::<Micros>(held.clone()).await == RP(125)).await;
    gate.open();
    Told::read(answer).await;

    // OpenAI's formats say it at the end. With the first output the bound becomes half a token for every byte.
    let shop = Shop::openai().await;
    let gate = Gate::new();
    shop.maker.next(Answer::text("satu dua").gate_after(2, &gate));
    let answer = shop.post("/v1/chat/completions", &streamed(chat("m-1", &long))).send().await.unwrap();
    let id = id_of(&answer);
    let held = format!("SELECT hold_last FROM requests WHERE public_id = '{id}'");
    let wanted = RP(20_000 / 2 + 1_024 + 100);
    eventually(PATIENCE, async || shop.world.db.one::<Micros>(held.clone()).await == wanted).await;
    gate.open();
    Told::read(answer).await;
    assert_eq!(shop.world.row(id).await.sums(), ("ok", 25, 2, 27));
    shop.world.is_clean().await;
}
