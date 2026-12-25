//! Money: nothing is ever spent twice, and nothing falls below zero (E05, E08 to E11).

use std::time::Duration;

use blance_money::{Micros, Usage};
use blance_shapes::CapPeriod;
use blance_store::ledger;
use blance_testkit::{Answer, Gate, Stop, eventually};
use futures_util::future::join_all;
use serde_json::json;

use crate::world::{PATIENCE, RP, Shop, Told, chat, id_of, message, streamed};

/// What one request of [`message`] holds when nothing is short.
async fn usual_hold(shop: &Shop) -> Micros {
    let told = shop.ask("/v1/messages", &message("m-1", "halo")).await;
    shop.world.row(told.id).await.hold_first
}

/// Sends 64 requests at once while no answer comes, and returns how many were accepted. All of them end well.
async fn rush(shop: &Shop) -> usize {
    let gate = Gate::new();
    shop.maker.always(Answer::text("satu").status_at(&gate));
    let body = message("m-1", "halo");
    let requests = (0..64).map(|_| shop.post("/v1/messages", &body).send());
    let answers = join_all(requests);
    let open = async {
        // All that could start have arrived at the provider, and the others have their answer.
        eventually(PATIENCE, async || {
            let held = shop.world.db.one::<i64>("SELECT count(*) FROM requests WHERE state = 'running'").await;
            shop.world.relay.in_flight() == usize::try_from(held).unwrap() && gate.arrived() > 0
        })
        .await;
        let running = shop.world.relay.in_flight();
        gate.open();
        running
    };
    let (answers, running) = tokio::join!(answers, open);
    let mut passed = 0;
    for answer in answers {
        let told = Told::read(answer.unwrap()).await;
        match told.status {
            200 => passed += 1,
            429 => {
                assert_eq!(told.code(), "credit_reserved");
                assert_eq!((told.header("retry-after"), told.header("x-should-retry")), (Some("10"), Some("true")));
            }
            other => panic!("{other}: {}", told.text),
        }
    }
    assert_eq!(passed, running);
    passed
}

// PAR-287, PAR-288
#[tokio::test]
async fn e05_64_parallel_requests_with_room_for_3_on_the_key_and_for_5_on_the_balance() {
    let shop = Shop::open().await;
    shop.world.set("limits.running", json!(100)).await;
    let hold = usual_hold(&shop).await;
    let key = shop.key.row;
    let cap = RP(28 + 10) + Micros::new(hold.get() * 3);
    shop.world.db.write(move |tx| ledger::set_cap(tx, key, cap, CapPeriod::Total, tx.now())).await;
    assert_eq!(rush(&shop).await, 3, "the key has room for three");

    let poor = shop.world.db.customer_with("ben", |new| new.credit = Micros::new(hold.get() * 5) + RP(10)).await;
    let key = shop.world.db.key_with(&poor, |key| key.cap = RP(900_000)).await;
    let shop = Shop { buyer: poor, key, ..shop };
    assert_eq!(rush(&shop).await, 5, "the balance has room for five");
    shop.world.is_clean().await;
    let below = "SELECT count(*) FROM wallets WHERE balance < 0 OR held <> 0";
    assert_eq!(shop.world.db.one::<i64>(below).await, 0);
}

#[tokio::test]
async fn e08_too_little_credit_lowers_the_limit_and_says_so() {
    let shop = Shop::open().await;
    // Rp 60.000 for a request that asks for 64.000 tokens of output at Rp 1 each.
    let buyer = shop.world.db.customer_with("ben", |new| new.credit = RP(61_200)).await;
    let key = shop.world.db.key_with(&buyer, |key| key.cap = RP(900_000)).await;
    let mut body = message("m-1", "halo");
    body["max_tokens"] = json!(64_000);
    shop.maker.next(Answer::long(64_000));
    let told = Told::read(shop.world.post("/v1/messages", &key, &body).send().await.unwrap()).await;
    assert_eq!(told.status, 200, "{}", told.text);
    let row = shop.world.row(told.id).await;
    let limit = row.limit_sent.unwrap();
    assert!((4_096..64_000).contains(&limit), "a third of what the money pays for: {limit}");
    assert_eq!(row.limit_asked, Some(64_000));
    assert_eq!(told.header("x-blance-max-tokens"), Some(limit.to_string().as_str()));
    assert_eq!(shop.maker.last().json()["max_tokens"], limit, "what was reserved is what is sent");
    assert_eq!(told.json()["stop_reason"], "max_tokens");

    // The answer was cut because money was short. Asking for the rest would be cut again: one refusal, no second answer.
    let calls = shop.maker.paid_calls();
    let told = Told::read(shop.world.post("/v1/messages", &key, &body).send().await.unwrap()).await;
    assert_eq!((told.status, told.code().as_str()), (402, "credit_balance_exhausted"), "{}", told.text);
    assert!(told.message().starts_with("Your last answer was cut at "), "{}", told.message());
    assert_eq!((told.header("x-should-retry"), shop.maker.paid_calls()), (Some("false"), calls));
    shop.world.is_clean().await;
}

// PAR-262, PAR-267
#[tokio::test]
async fn e08_below_the_floor_the_answer_is_402_with_the_numbers() {
    let shop = Shop::open().await;
    let key = shop.world.db.key_with(&shop.buyer, |key| key.cap = RP(3_000)).await;
    let mut body = message("m-1", "halo");
    body["max_tokens"] = json!(32_000);
    let told = Told::read(shop.world.post("/v1/messages", &key, &body).send().await.unwrap()).await;
    assert_eq!((told.status, told.code().as_str()), (402, "api_key_spend_limit_exceeded"));
    let text = told.message();
    assert!(text.starts_with("This key has Rp 3.000 left") && text.contains("ask for at most"), "{text}");
    assert_eq!(told.json()["error"]["type"], "billing_error");
    assert_eq!(told.header("x-should-retry"), Some("false"));
    // The same through the other family's format: other words around it, the same facts.
    let mut body = chat("m-1", "halo");
    body["max_completion_tokens"] = json!(32_000);
    let told = Told::read(shop.world.post("/v1/chat/completions", &key, &body).send().await.unwrap()).await;
    assert_eq!((told.status, told.json()["error"]["type"].as_str()), (402, Some("insufficient_quota")));
    assert_eq!(shop.maker.paid_calls(), 0);
    // What the customer sees in the list of refused requests.
    eventually(PATIENCE, async || {
        shop.world.refusals("code = 'api_key_spend_limit_exceeded' AND last_left = 3000000000").await == 2
    })
    .await;
}

#[tokio::test]
async fn e08_credit_that_is_held_gives_429_and_the_next_try_passes() {
    let shop = Shop::open().await;
    let hold = usual_hold(&shop).await;
    let key = shop.world.db.key_with(&shop.buyer, |key| key.cap = Micros::new(hold.get() * 3 / 2)).await;
    let gate = Gate::new();
    shop.maker.next(Answer::text("satu").status_at(&gate));
    let body = message("m-1", "halo");
    let first = tokio::spawn(shop.world.post("/v1/messages", &key, &body).send());
    gate.reached().await;
    for (attempt, wait) in [(None, "10"), (Some("0"), "2"), (Some("1"), "15"), (Some("2"), "45")] {
        let mut request = shop.world.post("/v1/messages", &key, &body);
        if let Some(attempt) = attempt {
            request = request.header("x-stainless-retry-count", attempt);
        }
        let told = Told::read(request.send().await.unwrap()).await;
        assert_eq!((told.status, told.code().as_str()), (429, "credit_reserved"));
        assert_eq!((told.header("retry-after"), told.header("x-should-retry")), (Some(wait), Some("true")));
    }
    gate.open();
    assert_eq!(first.await.unwrap().unwrap().status(), 200);
    let told = Told::read(shop.world.post("/v1/messages", &key, &body).send().await.unwrap()).await;
    assert_eq!(told.status, 200, "{}", told.text);
}

// PAR-291
#[tokio::test]
async fn relay_5_4_a_counted_size_lets_a_request_pass_that_the_bytes_would_refuse() {
    let shop = Shop::open().await;
    // 8.000 bytes of text are 25 tokens for this counter. The key has room for a tenth of the bytes.
    let key = shop.world.db.key_with(&shop.buyer, |key| key.cap = RP(2_000)).await;
    let body = message("m-1", &"kata ".repeat(1_600));
    let told = Told::read(shop.world.post("/v1/messages", &key, &body).send().await.unwrap()).await;
    assert_eq!(told.status, 200, "{}", told.text);
    let counts = |shop: &Shop| shop.maker.seen().iter().filter(|call| call.path.ends_with("count_tokens")).count();
    assert_eq!(counts(&shop), 1);
    // 25 counted, 5 % more, and the framing.
    assert_eq!(shop.world.row(told.id).await.hold_first, RP(25 + 2 + 1_024 + 100));

    // Without any hope nobody is asked.
    let empty = shop.world.db.key_with(&shop.buyer, |key| key.cap = RP(500)).await;
    let told = Told::read(shop.world.post("/v1/messages", &empty, &body).send().await.unwrap()).await;
    assert_eq!((told.status, counts(&shop)), (402, 1));
    // And with plenty of credit there is no reason to.
    assert_eq!(shop.ask("/v1/messages", &body).await.status, 200);
    assert_eq!(counts(&shop), 1);
}

#[tokio::test]
async fn relay_5_4_credit_that_goes_while_the_body_arrives_leads_to_a_count_and_not_to_a_refusal() {
    let shop = Shop::open().await;
    let key = shop.world.db.key_with(&shop.buyer, |key| key.cap = RP(10_000)).await;
    let body = message("m-1", &"kata ".repeat(1_600)).to_string();
    let (pieces, waiting) = tokio::sync::mpsc::channel::<Result<String, std::io::Error>>(2);
    let stream = futures_util::stream::unfold(waiting, |mut waiting| async {
        waiting.recv().await.map(|piece| (piece, waiting))
    });
    let request = shop.world.http.post(shop.world.url("/v1/messages")).header("authorization", key.bearer());
    let sent = tokio::spawn(request.body(reqwest::Body::wrap_stream(stream)).send());
    let (first, second) = body.split_at(500);
    pieces.send(Ok(first.to_owned())).await.unwrap();
    // The key was read while Rp 10.000 were free. Then another request takes most of it.
    shop.world.running(1).await;
    shop.world.db.hold(&key, &shop.model, 8_000).await;
    pieces.send(Ok(second.to_owned())).await.unwrap();
    drop(pieces);
    let told = Told::read(sent.await.unwrap().unwrap()).await;
    assert_eq!(told.status, 200, "{}", told.text);
    assert_eq!(shop.world.row(told.id).await.hold_first, RP(25 + 2 + 1_024 + 100), "the real size fits");
}

#[tokio::test]
async fn e09_input_that_does_not_fit_cancels_the_call_before_the_first_byte() {
    let shop = Shop::open().await;
    let key = shop.world.db.key_with(&shop.buyer, |key| key.cap = RP(5_000)).await;
    // The provider counts 50.000 tokens where the bytes allow about 1.150.
    let huge = Usage { input: 50_000, output: 1, ..Usage::default() };
    for stream in [true, false] {
        shop.world.db.sql("UPDATE wallets SET strict_bound = 0").await;
        shop.maker.next(Answer::text("satu dua").usage(huge));
        let body = if stream { streamed(message("m-1", "halo")) } else { message("m-1", "halo") };
        let told = Told::read(shop.world.post("/v1/messages", &key, &body).send().await.unwrap()).await;
        let row = shop.world.row(told.id).await;
        if stream {
            // Known at the start of the answer: refused with a proper status, free of charge.
            assert_eq!((told.status, told.code().as_str()), (402, "input_larger_than_reserved"), "{}", told.text);
            assert_eq!((row.state.as_str(), row.cost, row.absorbed), ("stopped", RP(0), RP(50_000)));
            assert_eq!(row.error_code.as_deref(), Some("input_larger_than_reserved"));
        } else {
            // Known only at the end: the answer is complete, the key pays what it has, the rest is ours.
            assert_eq!(told.status, 200);
            assert_eq!((row.state.as_str(), row.cost, row.absorbed), ("ok", RP(5_000), RP(45_001)));
        }
        let strict = "SELECT strict_bound FROM wallets WHERE user_id = 1";
        assert_eq!(shop.world.db.one::<i64>(strict).await, 1, "from now on the provider counts first");
    }
    shop.world.is_clean().await;

    let other = shop.world.db.key(&shop.buyer).await;
    shop.maker.forget();
    let body = message("m-1", "halo");
    let told = Told::read(shop.world.post("/v1/messages", &other, &body).send().await.unwrap()).await;
    assert_eq!(told.status, 200);
    let paths: Vec<String> = shop.maker.seen().iter().map(|call| call.path.clone()).collect();
    assert_eq!(paths, ["/v1/messages/count_tokens", "/v1/messages"]);
}

#[tokio::test]
async fn e10_a_request_belongs_to_the_day_in_which_it_was_reserved() {
    let shop = Shop::open().await;
    let key = shop.world.db.key_with(&shop.buyer, |key| (key.cap, key.period) = (RP(5_000), CapPeriod::Day)).await;
    let gate = Gate::new();
    shop.maker.next(Answer::text("satu").status_at(&gate));
    let body = message("m-1", "halo");
    let late = tokio::spawn(shop.world.post("/v1/messages", &key, &body).send());
    gate.reached().await;
    // It is 14:00 in Jakarta. Ten hours later a new day begins, and with it a new cap.
    shop.world.db.later(Duration::from_secs(10 * 3_600 - 30 * 60));
    shop.world.db.later(Duration::from_secs(30 * 60 + 1));
    let told = Told::read(shop.world.post("/v1/messages", &key, &body).send().await.unwrap()).await;
    assert_eq!(told.status, 200, "{}", told.text);
    gate.open();
    let _ = late.await.unwrap();
    shop.world.is_clean().await;
    let spent = format!("SELECT spent FROM api_keys WHERE id = {}", key.row.0);
    assert_eq!(shop.world.db.one::<Micros>(spent).await, RP(25 + 5), "only what was reserved today");
}

// PAR-285
#[tokio::test]
async fn e11_a_request_keeps_the_price_it_started_with() {
    let shop = Shop::open().await;
    let gate = Gate::new();
    shop.maker.next(Answer::text("satu dua tiga").gate_after(3, &gate));
    let answer = shop.post("/v1/messages", &streamed(message("m-1", "halo"))).send().await.unwrap();
    gate.reached().await;
    let model = shop.model.id;
    shop.world
        .db
        .write(move |tx| {
            tx.execute(
                "INSERT INTO prices (model_id, starts_at, input, output, write_5m, write_1h, read, created_at, created_by)
                 VALUES (?1, ?2, 9000000, 9000000, 9000000, 9000000, 9000000, ?2, 'operator:test')",
                (model, tx.now()),
            )?;
            Ok(())
        })
        .await;
    gate.open();
    let id = id_of(&answer);
    Told::read(answer).await;
    assert_eq!(shop.world.row(id).await.cost, RP(28), "the old price");
    let told = shop.ask("/v1/messages", &message("m-1", "halo")).await;
    assert_eq!(shop.world.row(told.id).await.cost, RP(9 * 30), "the new one, from the next request on");
}

// PAR-278, PAR-279, PAR-280, PAR-282
#[tokio::test]
async fn e11_long_prompts_caches_and_prices_for_one_request() {
    // One format counts what came from the cache beside the input, the other inside it.
    let claude = (Shop::open().await, "/v1/messages", message("m-2", "halo"));
    let gpt = (Shop::openai().await, "/v1/chat/completions", chat("m-2", "halo"));
    for (shop, path, body) in [claude, gpt] {
        for slug in ["m-2", "m-3"] {
            shop.world.db.model(slug, shop.provider).await;
        }
        shop.world
            .db
            .write(|tx| {
                tx.execute_batch(
                    "INSERT INTO prices (model_id, starts_at, input, output, write_5m, write_1h, read, long_over, long_input,
                                         long_output, long_write_5m, long_write_1h, long_read, created_at, created_by)
                     SELECT id, 1, 2000000, 10000000, 3000000, 4000000, 1000000, 100000, 20000000, 100000000, 30000000,
                            40000000, 10000000, created_at, 'operator:test' FROM models WHERE slug = 'm-2';
                     INSERT INTO prices (model_id, starts_at, unit, per_request, write_5m, write_1h, read, created_at,
                                         created_by)
                     SELECT id, 1, 'request', 652000000, 0, 0, 0, created_at, 'operator:test' FROM models WHERE slug = 'm-3';
                     UPDATE models SET tool_overhead = 0;",
                )?;
                Ok(())
            })
            .await;
        let ask = async |usage: Usage| {
            shop.maker.next(Answer::text("satu").usage(usage));
            let mut body = body.clone();
            if path == "/v1/messages" {
                body["cache_control"] = json!({"type": "ephemeral", "ttl": "1h"});
            }
            let told = shop.ask(path, &body).await;
            assert_eq!(told.status, 200, "{}", told.text);
            shop.world.row(told.id).await.cost
        };
        let parts = Usage { input: 100, write_5m: 10, write_1h: 5, read: 1_000, output: 7, thinking: 0 };
        assert_eq!(ask(parts).await, RP(100 * 2 + 10 * 3 + 5 * 4 + 1_000 + 7 * 10), "{path}");
        // Exactly at the step it is still short. One more, and everything has the long price.
        let at = Usage { read: 100_000, output: 1, ..Usage::default() };
        assert_eq!(ask(at).await, RP(100_000 + 10), "{path}");
        let above = Usage { read: 100_000, input: 1, output: 1, ..Usage::default() };
        shop.world.db.credit(shop.buyer.user, RP(2_000_000)).await;
        let key = shop.key.row;
        shop.world.db.write(move |tx| ledger::set_cap(tx, key, RP(2_500_000), CapPeriod::Total, tx.now())).await;
        assert_eq!(ask(above).await, RP(1_000_000 + 20 + 100), "{path}");

        let mut flat = body.clone();
        flat["model"] = json!("m-3");
        let row = shop.world.row(shop.ask(path, &flat).await.id).await;
        assert_eq!((row.hold_first, row.cost), (RP(652), RP(652)), "{path}: one price, whatever it used");
        shop.world.is_clean().await;
    }
}

#[tokio::test]
async fn par_159_a_model_without_a_price_is_refused_and_never_free() {
    let shop = Shop::open().await;
    // The database takes no model on sale without a price. The first one of this model begins tomorrow.
    shop.world
        .db
        .write(|tx| {
            tx.execute_batch(
                "INSERT INTO models (slug, name, maker, context_tokens, max_output, default_output, created_at, updated_at)
                 SELECT 'm-2', 'M Two', maker, context_tokens, max_output, default_output, created_at, updated_at FROM models;
                 INSERT INTO prices (model_id, starts_at, input, output, write_5m, write_1h, read, created_at, created_by)
                 SELECT id, created_at + 86400000, 1, 1, 1, 1, 1, created_at, 'operator:test' FROM models WHERE slug = 'm-2';
                 INSERT INTO routes (model_id, provider_id, upstream_model) VALUES (2, 1, 'm-2');
                 UPDATE models SET state = 'on' WHERE slug = 'm-2';",
            )?;
            Ok(())
        })
        .await;
    let told = shop.ask("/v1/messages", &message("m-2", "halo")).await;
    assert_eq!((told.status, told.code().as_str()), (404, "model_not_found"), "{}", told.text);
    shop.world.db.later(Duration::from_secs(86_400));
    eventually(PATIENCE, async || shop.ask("/v1/messages", &message("m-2", "halo")).await.status == 200).await;
    shop.world.is_clean().await;
}

#[tokio::test]
async fn anthropic_8_3_a_refusal_that_the_provider_does_not_bill_is_free_and_keeps_its_numbers() {
    let shop = Shop::open().await;
    for (category, cost) in [("cyber", 0), ("bio", 25)] {
        shop.maker.next(Answer::empty().stop(Stop::Refused(category.to_owned())));
        let told = shop.ask("/v1/messages", &message("m-1", "halo")).await;
        assert_eq!(told.status, 200);
        let row = shop.world.row(told.id).await;
        assert_eq!((row.state.as_str(), row.input, row.cost), ("ok", 25, RP(cost)), "{category}");
    }
}

// PAR-289
#[tokio::test]
async fn relay_5_4_core_always_sends_the_limit_that_it_reserved() {
    let shop = Shop::openai().await;
    for (path, field, body) in [
        (
            "/v1/chat/completions",
            "max_completion_tokens",
            json!({"model": "m-1", "messages": [{"role": "user", "content": "x"}]}),
        ),
        ("/v1/responses", "max_output_tokens", json!({"model": "m-1", "input": "x"})),
        ("/v1/responses", "max_output_tokens", json!({"model": "m-1", "input": "x", "max_output_tokens": null})),
    ] {
        let told = shop.ask(path, &body).await;
        assert_eq!((told.status, told.header("x-blance-max-tokens")), (200, Some("32000")), "{}", told.text);
        assert_eq!(shop.maker.last().json()[field], 32_000, "the model's usual limit");
        let row = shop.world.row(told.id).await;
        assert_eq!((row.limit_asked, row.limit_sent), (Some(32_000), Some(32_000)));
    }
}
