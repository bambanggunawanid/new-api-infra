//! Good answers: native and converted, as a stream and in one piece.

use std::time::Duration;

use blance_testkit::{Answer, Chunks, End, Gate};
use futures_util::future::join_all;
use serde_json::Value;

use crate::world::{RP, Shop, Told, chat, events, id_of, message, responses, streamed};

#[tokio::test]
async fn relay_5_1_a_native_answer_passes_byte_for_byte_and_is_charged_exactly() {
    let shop = Shop::open().await;
    for stream in [false, true] {
        shop.maker.next(Answer::text("satu dua tiga"));
        let body = if stream { streamed(message("m-1", "halo")) } else { message("m-1", "halo") };
        let told = shop.ask("/v1/messages", &body).await;
        assert_eq!((told.status, told.broken), (200, false), "{}", told.text);
        let sent = shop.maker.last().bytes_sent();
        assert_eq!(told.text.len() as u64, sent, "every byte and none more");
        let row = shop.world.row(told.id).await;
        assert_eq!(row.sums(), ("ok", 25, 3, 28));
        assert_eq!((row.http_status, row.streamed, row.estimated), (Some(200), stream, false));
        assert!(row.first_byte && row.upstream_id.is_some() && row.core_us.unwrap() > 0);
        assert_eq!((row.stop_reason.as_deref(), row.limit_sent), (Some("end_turn"), Some(100)));
        let timing = told.header("server-timing").unwrap();
        let names: Vec<&str> = timing.split(", ").map(|part| part.split_once(";dur=").unwrap().0).collect();
        assert_eq!(names, ["auth", "reserve", "upstream"], "{timing}");
    }
    assert!(shop.maker.refused().is_empty(), "{:?}", shop.maker.refused());
    shop.world.is_clean().await;
}

#[tokio::test]
async fn relay_5_2_openai_formats_pass_in_their_own_form() {
    let shop = Shop::openai().await;
    for (path, body) in [("/v1/chat/completions", chat("m-1", "halo")), ("/v1/responses", responses("m-1", "halo"))] {
        for stream in [false, true] {
            shop.maker.next(Answer::text("satu dua tiga"));
            let body = if stream { streamed(body.clone()) } else { body.clone() };
            let told = shop.ask(path, &body).await;
            assert_eq!((told.status, told.broken), (200, false), "{path}: {}", told.text);
            assert_eq!(shop.world.row(told.id).await.sums(), ("ok", 25, 3, 28), "{path} {stream}");
        }
    }
    assert!(shop.maker.refused().is_empty(), "{:?}", shop.maker.refused());
    shop.world.is_clean().await;
}

/// Reads until the text has this word.
async fn read_until(answer: &mut reqwest::Response, text: &mut String, word: &str) {
    while !text.contains(word) {
        let piece = tokio::time::timeout(Duration::from_secs(5), answer.chunk()).await;
        let piece = piece.unwrap_or_else(|_| panic!("no {word} in {text}")).unwrap();
        text.push_str(std::str::from_utf8(&piece.unwrap_or_else(|| panic!("{text} ended without {word}"))).unwrap());
    }
}

/// How each format looks while nothing comes from the provider: path, body, the sign of life.
fn formats() -> [(&'static str, Value, &'static str); 3] {
    [
        ("/v1/messages", message("m-1", "halo"), "event: ping"),
        ("/v1/chat/completions", chat("m-1", "halo"), ": ping"),
        ("/v1/responses", responses("m-1", "halo"), ": ping"),
    ]
}

async fn shop_for(path: &str) -> Shop {
    if path == "/v1/messages" { Shop::open().await } else { Shop::openai().await }
}

#[tokio::test]
async fn relay_5_6_every_piece_passes_as_it_comes_however_it_is_cut() {
    for (path, body, _) in formats() {
        let shop = shop_for(path).await;
        for (chunks, crlf) in [(Chunks::Every(1), false), (Chunks::Every(7), true), (Chunks::Every(1 << 20), false)] {
            let answer = Answer::text("satu dua tiga").chunks(chunks);
            shop.maker.next(if crlf { answer.crlf() } else { answer });
            let told = shop.ask(path, &streamed(body.clone())).await;
            assert_eq!((told.status, told.broken), (200, false), "{path}: {}", told.text);
            assert_eq!(shop.world.row(told.id).await.sums(), ("ok", 25, 3, 28), "{path}");
        }
        // The first words are out while the provider still writes.
        let gate = Gate::new();
        shop.maker.next(Answer::text("satu dua tiga").gate_after(5, &gate));
        let mut answer = shop.post(path, &streamed(body)).send().await.unwrap();
        let mut text = String::new();
        read_until(&mut answer, &mut text, "satu").await;
        assert!(!text.contains("tiga"));
        gate.open();
        read_until(&mut answer, &mut text, "tiga").await;
    }
}

#[tokio::test]
async fn relay_5_6_a_silent_provider_is_bridged_with_signs_of_life() {
    for (path, body, sign) in formats() {
        let shop = shop_for(path).await;
        let gate = Gate::new();
        shop.maker.next(Answer::text("satu dua tiga").pings(0).gate_after(4, &gate));
        let mut answer = shop.post(path, &streamed(body)).send().await.unwrap();
        gate.reached().await;
        let mut text = String::new();
        read_until(&mut answer, &mut text, "\n\n").await;
        for _ in 0..2 {
            // Every sign is told by its own text, so what was read before does not count.
            let mut since = String::new();
            shop.world.db.later(Duration::from_secs(16));
            read_until(&mut answer, &mut since, sign).await;
            text.push_str(&since);
        }
        gate.open();
        let id = id_of(&answer);
        let told = Told::read(answer).await;
        let all = format!("{text}{}", told.text);
        assert!(!told.broken && all.contains("tiga"), "{all}");
        assert!(!events(&all).is_empty(), "the stream is still well-formed");
        assert_eq!(shop.world.row(id).await.sums(), ("ok", 25, 3, 28));
    }
}

#[tokio::test]
async fn relay_5_6_without_a_status_core_begins_the_answer_after_90_s() {
    for (path, body, sign) in formats() {
        let shop = shop_for(path).await;
        for stream in [true, false] {
            let gate = Gate::new();
            shop.maker.next(Answer::text("satu dua tiga").pings(0).status_at(&gate));
            let sent = if stream { streamed(body.clone()) } else { body.clone() };
            let request = tokio::spawn(shop.post(path, &sent).send());
            gate.reached().await;
            shop.world.db.later(Duration::from_secs(89));
            tokio::task::yield_now().await;
            assert!(!request.is_finished(), "nothing is said before");
            shop.world.db.later(Duration::from_secs(2));
            let answer = tokio::time::timeout(Duration::from_secs(5), request).await.unwrap().unwrap().unwrap();
            assert_eq!(answer.status(), 200);
            gate.open();
            let told = Told::read(answer).await;
            assert!(!told.broken);
            if stream {
                assert!(told.text.starts_with(sign) && told.text.contains("tiga"), "{}", told.text);
            } else {
                assert!(told.text.starts_with(' '), "JSON may begin with spaces");
                assert!(told.json().to_string().contains("satu dua tiga"));
                assert_eq!(told.header("content-length"), None);
            }
            assert_eq!(shop.world.row(told.id).await.sums(), ("ok", 25, 3, 28), "{path} {stream}");
        }
    }
}

#[tokio::test]
async fn e16_an_answer_in_one_piece_may_take_400_seconds() {
    let shop = Shop::open().await;
    let gate = Gate::new();
    shop.maker.next(Answer::text("satu dua tiga").status_at(&gate));
    let request = tokio::spawn(shop.post("/v1/messages", &message("m-1", "halo")).send());
    gate.reached().await;
    shop.world.db.later(Duration::from_secs(91));
    let mut answer = request.await.unwrap().unwrap();
    // The edge cuts a connection that is silent for 125 seconds. A space comes every 15.
    let mut spaces = answer.chunk().await.unwrap().unwrap().len();
    for _ in 0..20 {
        shop.world.db.later(Duration::from_secs(16));
        let piece = tokio::time::timeout(Duration::from_secs(5), answer.chunk()).await.unwrap().unwrap().unwrap();
        assert!(piece.iter().all(|byte| *byte == b' '));
        spaces += piece.len();
    }
    assert!((20..=22).contains(&spaces), "{spaces}");
    gate.open();
    let told = Told::read(answer).await;
    assert_eq!((told.broken, told.json()["content"][0]["text"].as_str()), (false, Some("satu dua tiga")));
    let row = shop.world.row(told.id).await;
    assert_eq!((row.sums(), row.http_status), (("ok", 25, 3, 28), Some(200)));
}

#[tokio::test]
async fn relay_5_6_a_failure_after_the_early_200_never_looks_like_an_answer() {
    let shop = Shop::open().await;
    for stream in [true, false] {
        let gate = Gate::new();
        shop.maker.next(Answer::error(blance_testkit::ApiError::internal()).status_at(&gate));
        let body = if stream { streamed(message("m-1", "halo")) } else { message("m-1", "halo") };
        let request = tokio::spawn(shop.post("/v1/messages", &body).send());
        gate.reached().await;
        shop.world.db.later(Duration::from_secs(91));
        let answer = request.await.unwrap().unwrap();
        gate.open();
        let told = Told::read(answer).await;
        if stream {
            assert!(!told.broken, "a stream has a place for errors");
            let (name, error) = told.events().pop().unwrap();
            assert_eq!((name.as_str(), error["error"]["type"].as_str()), ("error", Some("api_error")));
            assert!(!told.text.contains("message_stop"));
        } else {
            assert!(told.broken && told.text.trim().is_empty(), "the connection breaks: {}", told.text);
        }
        let row = shop.world.row(told.id).await;
        assert_eq!((row.sums(), row.http_status), (("failed", 0, 0, 0), Some(200)));
        assert_eq!(row.error_code.as_deref(), Some("provider_unreachable"));
    }
    shop.world.is_clean().await;
}

#[tokio::test]
async fn e14_a_provider_that_falls_silent_is_given_up_after_300_s() {
    for (path, body, _) in formats() {
        let shop = shop_for(path).await;
        shop.maker.next(Answer::text("satu dua tiga empat").hang_after(5));
        let mut answer = shop.post(path, &streamed(body)).send().await.unwrap();
        let mut text = String::new();
        read_until(&mut answer, &mut text, "satu").await;
        for _ in 0..21 {
            shop.world.db.later(Duration::from_secs(15));
            tokio::task::yield_now().await;
        }
        let id = id_of(&answer);
        let told = Told::read(answer).await;
        assert!(
            told.text.contains("The model stopped sending. What had arrived until then is charged."),
            "{}",
            told.text
        );
        let row = shop.world.row(id).await;
        assert_eq!((row.state.as_str(), row.error_code.as_deref()), ("cut", Some("provider_timeout")));
        assert!(row.cost > RP(0) && row.output >= 1, "{row:?}");
        assert!(shop.maker.last().ended_within(Duration::from_secs(2)).await == End::ClientLeft);
        shop.world.is_clean().await;
    }
}

#[tokio::test]
async fn relay_5_6_nothing_runs_longer_than_60_minutes() {
    let shop = Shop::open().await;
    let gate = Gate::new();
    shop.maker.next(Answer::text("satu dua tiga").gap(Duration::from_millis(1)).gate_after(4, &gate));
    let mut answer = shop.post("/v1/messages", &streamed(message("m-1", "halo"))).send().await.unwrap();
    let mut text = String::new();
    read_until(&mut answer, &mut text, "satu").await;
    // Whatever the other limits say, this one is the last.
    shop.world.db.later(Duration::from_secs(3_601));
    let id = id_of(&answer);
    let told = Told::read(answer).await;
    assert!(told.text.contains("A request may run for 60 minutes."), "{}", told.text);
    assert_eq!(shop.world.row(id).await.state, "stopped");
}

#[tokio::test]
async fn relay_5_1_the_settlement_is_queued_before_the_last_chunk() {
    for (path, body, _) in formats() {
        let shop = shop_for(path).await;
        // The key has room for one request at a time: a hold that is still there would be seen at once.
        let key = shop.world.db.key_with(&shop.buyer, |key| key.cap = RP(2_500)).await;
        for round in 0..30 {
            let body = if round % 2 == 0 { streamed(body.clone()) } else { body.clone() };
            let told = Told::read(shop.world.post(path, &key, &body).send().await.unwrap()).await;
            assert_eq!(told.status, 200, "round {round}: {}", told.text);
        }
        shop.world.is_clean().await;
    }
}

#[tokio::test]
async fn relay_5_6_receipts_are_for_our_own_programs() {
    let shop = Shop::open().await;
    let balance = |rupiah: i64| Some(rupiah * 1_000_000);
    let desktop = shop
        .world
        .db
        .key_with(&shop.buyer, |key| {
            key.kind = blance_shapes::KeyKind::Device;
        })
        .await;
    for (key, sees_balance) in [(&shop.key, false), (&desktop, true)] {
        let ask = async |body: Value| {
            let request = shop.world.post("/v1/messages", key, &body).header("x-blance-receipt", "1");
            Told::read(request.send().await.unwrap()).await
        };
        let told = ask(streamed(message("m-1", "halo"))).await;
        let (name, receipt) = told.events().pop().unwrap();
        assert_eq!((name.as_str(), receipt["type"].as_str()), ("blance_receipt", Some("blance_receipt")));
        assert_eq!((receipt["cost_idr_micro"].as_i64(), receipt["output_tokens"].as_i64()), (balance(30), Some(5)));
        assert_eq!(receipt["request_id"], told.id.to_string());
        assert_eq!(receipt.get("balance_idr_micro").is_some_and(Value::is_i64), sees_balance, "{receipt}");
        assert!(receipt["key_left_idr_micro"].as_i64().unwrap() > 0);

        let told = ask(message("m-1", "halo")).await;
        assert_eq!(told.header("x-blance-cost-idr-micro"), Some("30000000"));
        assert_eq!(told.header("x-blance-output-tokens"), Some("5"));
        assert_eq!(told.header("x-blance-balance-idr-micro").is_some(), sees_balance);
    }
    // Nobody else gets one, and the format of the provider stays clean.
    let told = shop.ask("/v1/messages", &streamed(message("m-1", "halo"))).await;
    assert!(!told.text.contains("blance"));
    assert!(!told.headers.keys().any(|name| name.as_str().starts_with("x-blance-")));
}

#[tokio::test]
async fn relay_5_6_many_streams_at_once_do_not_mix() {
    let shop = Shop::openai().await;
    shop.maker.when(|ask| {
        let word = ask.body["messages"][0]["content"].as_str()?;
        Some(Answer::text(&format!("{word} {word} {word}")).gap(Duration::from_millis(1)))
    });
    let work = (0..60).map(|n| {
        let request = shop.post("/v1/chat/completions", &streamed(chat("m-1", &format!("w{n}w")))).send();
        async move { (n, Told::read(request.await.unwrap()).await) }
    });
    let answers = join_all(work).await;
    let running = answers.iter().filter(|(_, told)| told.status == 200).count();
    assert!(running >= 20, "the limit of an account lets 20 run");
    for (n, told) in answers.iter().filter(|(_, told)| told.status == 200) {
        let words = told.text.matches(&format!("w{n}w")).count();
        assert_eq!((words, told.text.matches('w').count()), (3, 6), "{}", told.text);
    }
    shop.world.is_clean().await;
}
