//! What a provider says about usage: read wherever it stands, believed as far as it is possible, and doubted aloud where it
//! cannot be true (10-money.md 3.3, 20-relay.md 5.7).

use blance_money::Usage;
use blance_testkit::{Answer, ApiError, Gate, eventually};
use serde_json::json;

use crate::world::{PATIENCE, RP, Shop, chat, formats, id_of, message, shop_for, streamed};

// PAR-283
#[tokio::test]
async fn e14_a_complete_answer_without_numbers_is_counted_by_us_and_reported() {
    for (path, body) in formats() {
        let shop = shop_for(path).await;
        for stream in [false, true] {
            shop.maker.next(Answer::text("satu dua tiga empat lima enam").without_usage());
            let sent = if stream { streamed(body.clone()) } else { body.clone() };
            let told = shop.ask(path, &sent).await;
            assert_eq!((told.status, told.broken), (200, false), "{path}: {}", told.text);
            let row = shop.world.row(told.id).await;
            assert_eq!((row.state.as_str(), row.estimated), ("ok", true));
            assert!(row.input >= 1 && row.output >= 5 && row.cost > RP(5), "{path}: {row:?}");
        }
        eventually(PATIENCE, async || {
            shop.world.db.one::<i64>("SELECT count(*) FROM outbox WHERE dedupe_key LIKE 'no-usage:%'").await == 1
        })
        .await;
        shop.world.is_clean().await;
    }
}

#[tokio::test]
async fn par_283_numbers_that_cannot_be_true_are_charged_as_far_as_possible_and_told() {
    let huge = 1 << 62;
    // What the provider reports, what is charged for a context of 200.000 and a limit of 100, and what the operators read.
    for (usage, charged, told) in [
        (Usage { input: huge, output: 1, ..Usage::default() }, (200_000, 1), "much-usage"),
        (Usage { input: 25, output: huge, ..Usage::default() }, (25, 1_124), "much-usage"),
        (Usage { input: 25, output: 30_000, thinking: 29_999, ..Usage::default() }, (25, 1_124), "much-usage"),
        (Usage { input: 0, output: 5, ..Usage::default() }, (0, 5), "zero-usage"),
        (Usage { input: 25, output: 0, ..Usage::default() }, (25, 0), "zero-usage"),
    ] {
        for openai in [false, true] {
            let shop = if openai { Shop::openai().await } else { Shop::open().await };
            let path = if openai { "/v1/chat/completions" } else { "/v1/messages" };
            let body = if openai { chat("m-1", "halo") } else { message("m-1", "halo") };
            for _ in 0..2 {
                shop.maker.next(Answer::text("satu dua").usage(usage).ignoring_the_limit());
                let answer = shop.ask(path, &body).await;
                assert_eq!(answer.status, 200, "{}", answer.text);
                let row = shop.world.row(answer.id).await;
                let sums = ("ok", charged.0, charged.1, charged.0 + charged.1);
                assert_eq!((row.sums(), row.absorbed, row.estimated), (sums, RP(0), false), "{path} {usage:?}");
            }
            // Once a day, not for every answer.
            shop.world.told_operators(told, 1).await;
            shop.world.is_clean().await;
        }
    }
}

#[tokio::test]
async fn openai_7_numbers_are_found_in_every_place_and_form_and_never_added_twice() {
    let shop = Shop::openai().await;
    let words = "satu dua tiga empat ".repeat(20);
    let chunk = |text: &str, stop: &str, usage: &str| {
        let choice = format!(r#"{{"index":0,"delta":{{"content":"{text}"}},"finish_reason":{stop}}}"#);
        format!("data: {{\"id\":\"a\",\"choices\":[{choice}],\"usage\":{usage}}}\n\n")
    };
    let only = |usage: &str| format!("data: {{\"id\":\"a\",\"choices\":[],\"usage\":{usage}}}\n\n");
    let whole = chunk(&words, "\"stop\"", "null");
    let good = r#"{"prompt_tokens":25,"completion_tokens":80,"total_tokens":105}"#;
    let done = "data: [DONE]\n\n";
    // The prompt has 19 bytes, so our own count is 5. The answer has 400 bytes, which are 100 tokens, and that is its limit.
    let (reported, own) = ((25, 80, false), (5, 100, true));
    for (what, body, (input, output, estimated)) in [
        ("at the end", whole.clone() + &only(good) + done, reported),
        ("after the end marker", whole.clone() + done + &only(good), reported),
        ("three times", chunk(&words, "\"stop\"", good) + &only(good) + &only(good) + done, reported),
        ("with a point", whole.clone() + &only(r#"{"prompt_tokens":25.0,"completion_tokens":80.0}"#) + done, reported),
        (
            "more from the cache than there was",
            whole.clone()
                + &only(
                    r#"{"prompt_tokens":25,"completion_tokens":80,"prompt_tokens_details":{"cached_tokens":99999}}"#,
                )
                + done,
            reported,
        ),
        (
            "only at the start",
            chunk(&words, "null", r#"{"prompt_tokens":25,"completion_tokens":0}"#)
                + &chunk("x", "\"stop\"", "null")
                + done,
            (25, 100, true),
        ),
        ("as text", whole.clone() + &only(r#"{"prompt_tokens":"25","completion_tokens":"80"}"#) + done, own),
        ("broken", whole.clone() + "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":25,\n\n" + done, own),
        ("null", whole.clone() + &only("null") + done, own),
        ("empty", whole.clone() + &only("{}") + done, own),
        ("below zero", whole + &only(r#"{"prompt_tokens":-25,"completion_tokens":-80}"#) + done, (0, 0, false)),
    ] {
        shop.maker.next(Answer::raw(200, "text/event-stream", body));
        let told = shop.ask("/v1/chat/completions", &streamed(chat("m-1", "halo halo halo halo"))).await;
        let row = shop.world.row(told.id).await;
        assert_eq!((row.sums(), row.estimated), (("ok", input, output, input + output), estimated), "{what}");
    }
    shop.world.is_clean().await;
}

#[tokio::test]
async fn money_3_3_a_request_may_end_in_any_way_at_any_event_and_is_settled_once() {
    for (path, body) in formats() {
        let shop = shop_for(path).await;
        let mut body = streamed(body);
        for name in ["max_completion_tokens", "max_output_tokens", "max_tokens"] {
            if body.get(name).is_some() {
                body[name] = json!(1_000);
            }
        }
        let answer = || Answer::text("satu dua").think(300);
        shop.maker.next(answer());
        let events = shop.ask(path, &body).await.events().len();
        assert!(events >= 5, "{path}: {events}");
        for at in 0..events {
            for how in ["error", "leave", "cut without numbers"] {
                let (gate, answer) = (Gate::new(), answer());
                shop.maker.next(match how {
                    "error" => answer.error_after(at, ApiError::overloaded()),
                    "leave" => answer.gate_after(at, &gate),
                    _ => answer.without_usage().cut_after(at),
                });
                let id = if how == "leave" {
                    // Before the first event there is no answer yet that somebody could leave.
                    let sent = tokio::spawn(shop.post(path, &body).send());
                    gate.reached().await;
                    sent.abort();
                    let _ = sent.await;
                    gate.open();
                    let id = "SELECT public_id FROM requests ORDER BY id DESC LIMIT 1";
                    shop.world.db.one::<String>(id).await.parse().unwrap()
                } else {
                    let answer = shop.post(path, &body).send().await.unwrap();
                    let id = id_of(&answer);
                    let _ = answer.bytes().await;
                    id
                };
                let row = shop.world.row(id).await;
                let what = format!("{path} {how} after {at}: {row:?}");
                assert_eq!(row.absorbed, RP(0), "{what}");
                match row.state.as_str() {
                    "failed" => assert_eq!(row.cost, RP(0), "{what}"),
                    "left" => assert!(row.cost > RP(300) && !row.estimated, "the numbers were waited for: {what}"),
                    "cut" | "ok" => assert!(row.cost <= RP(1_100), "{what}"),
                    _ => panic!("{what}"),
                }
                shop.world.is_clean().await;
            }
        }
    }
}
