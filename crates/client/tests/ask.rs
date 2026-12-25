//! Asking a model: the stream, its end, its receipt, and above all what is never sent twice.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "a test ends where something is wrong")]

mod common;

use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use blance_client::ask::{Answer, Cost, Finished, Lost, Models, Part, Question, Stop, Turn, Why, cost_of};
use blance_client::{Account, Error, Http, Kind, Limits};
use blance_common::Origin;
use blance_money::Micros;
use blance_shapes::{ApiError, Code, Endpoint, Page, RequestState};
use blance_wire::Dialect;
use common::facts::{self, KEY, REQUEST, TOKEN, answer_stream, key_id, request_id};
use common::raw::Raw;
use common::{EVIL, Stand, cut, endless, hang, http, http_with, json, secret, text};

const EVENTS: &str = "text/event-stream; charset=utf-8";
const ASK: &str = "POST /v1/messages";

fn question() -> Question {
    Question { model: "m".into(), system: String::new(), turns: vec![Turn::user("Halo?")], longest: 1024 }
}

fn models(stand: &Stand, http: &Http) -> Models {
    Models::new(http, &stand.origin(), &stand.api(), secret(KEY))
}

fn streamed(body: String) -> axum::response::Response {
    let mut response = text(200, EVENTS, body);
    response.headers_mut().insert("x-request-id", REQUEST.parse().unwrap());
    response
}

fn refused(error: &blance_wire::error::ApiError) -> axum::response::Response {
    let mut response =
        text(error.status(Dialect::Messages), "application/json", error.body(Dialect::Messages, REQUEST));
    for (name, value) in error.headers(Dialect::Messages) {
        response.headers_mut().insert(name, value.parse().unwrap());
    }
    response
}

/// Everything until the end: the text, and how it ended.
async fn all(mut answer: Answer) -> (String, Result<Finished, Box<Lost>>) {
    let mut text = String::new();
    loop {
        match answer.next().await {
            Ok(Some(Part::Text(piece))) => text.push_str(&piece),
            Ok(Some(Part::Thinking(_))) => {}
            Ok(Some(Part::Done(finished))) => {
                assert_eq!(answer.next().await.unwrap(), None);
                return (text, Ok(*finished));
            }
            Ok(None) => panic!("an end without a last part"),
            Err(lost) => {
                assert_eq!(answer.next().await.unwrap(), None);
                return (text, Err(lost));
            }
        }
    }
}

#[tokio::test]
async fn an_answer_arrives_with_its_receipt() {
    let (stand, (http, ..)) = (Stand::new().await, http());
    stand.on(ASK, |_| {
        let mut response = streamed(answer_stream());
        response.headers_mut().insert("x-blance-max-tokens", 900.into());
        response
    });
    let answer = models(&stand, &http).ask(&question()).await.unwrap();
    assert_eq!((answer.request_id(), answer.lowered_to()), (Some(request_id()), Some(900)));
    let (text, end) = all(answer).await;
    let end = end.unwrap();
    assert_eq!(text, "Halo dunia 🙂");
    assert_eq!((end.stop, end.input_tokens, end.output_tokens), (Stop::End, 1204, 312));
    assert_eq!(end.receipt.unwrap(), facts::stream_receipt());
    let seen = &stand.seen(ASK)[0];
    assert_eq!(seen.header("authorization"), format!("Bearer {KEY}"));
    assert_eq!((seen.header("x-blance-receipt"), seen.header("anthropic-version")), ("1", "2023-06-01"));
    assert_eq!((&seen.json()["stream"], &seen.json()["max_tokens"]), (&true.into(), &1024.into()));
}

#[tokio::test]
async fn a_stream_cut_at_any_byte_is_never_an_answer_and_never_sent_again() {
    let body = answer_stream();
    let head = format!("HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nx-request-id: {REQUEST}\r\n\r\n");
    let stop_at = body.find("event: message_stop").unwrap();
    // `message_stop` counts when its data line is whole, with or without the blank line behind it.
    let complete = stop_at + "event: message_stop\ndata: {\"type\":\"message_stop\"}".len();
    let (http, pause, _) = http();
    for cut in 0..=body.len() {
        let raw = Raw::new(vec![[head.as_bytes(), &body.as_bytes()[..cut]].concat()]).await;
        let origin = Origin::parse(&format!("http://127.0.0.1:{}", raw.port)).unwrap();
        let answer = Models::new(&http, &origin, &origin, secret(KEY)).ask(&question()).await.unwrap();
        let (text, end) = all(answer).await;
        assert!("Halo dunia 🙂".starts_with(&text), "{cut}: {text}");
        match end {
            Ok(end) => {
                assert!(cut >= complete, "{cut}");
                assert_eq!((text.as_str(), end.output_tokens), ("Halo dunia 🙂", 312));
                assert_eq!(end.receipt.is_some(), cut + 2 >= body.len(), "{cut}");
            }
            Err(lost) => {
                assert!(cut < complete, "{cut}");
                assert!(lost.may_be_charged() && lost.request == Some(request_id()));
                assert_eq!((lost.kind(), lost.kind().exit_code()), (Kind::Network, 5));
            }
        }
        assert_eq!(raw.asked.load(Ordering::SeqCst), 1, "{cut}: a question may be charged, so it goes out once");
    }
    assert!(pause.taken().is_empty());
}

#[tokio::test]
async fn an_answer_cut_before_its_headers_are_whole_is_lost_and_not_repeated() {
    let whole = format!("HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nx-request-id: {REQUEST}\r\n\r\n");
    let (http, ..) = http();
    for cut in 0..whole.len() {
        let raw = Raw::new(vec![whole.as_bytes()[..cut].to_vec()]).await;
        let origin = Origin::parse(&format!("http://127.0.0.1:{}", raw.port)).unwrap();
        let Err(lost) = Models::new(&http, &origin, &origin, secret(KEY)).ask(&question()).await else {
            panic!("{cut}: half a head is no answer");
        };
        assert!(lost.may_be_charged() && lost.request.is_none(), "{cut}");
        assert_eq!(raw.asked.load(Ordering::SeqCst), 1, "{cut}");
    }
}

#[tokio::test]
async fn an_error_in_the_stream_ends_it_with_the_servers_words() {
    let (stand, (http, ..)) = (Stand::new().await, http());
    let error = blance_wire::error::ApiError::new(
        blance_wire::error::Code::ProviderBusy,
        format!("The model's maker is overloaded. {EVIL}"),
    );
    let frames = blance_wire::error::error_frames(Dialect::Messages, &error, REQUEST, &Default::default());
    let begin = answer_stream().split("event: content_block_stop").next().unwrap().to_owned();
    let body = format!("{begin}{}", String::from_utf8_lossy(&frames));
    stand.on(ASK, move |_| text(200, EVENTS, body.clone()));
    let (text, end) = all(models(&stand, &http).ask(&question()).await.unwrap()).await;
    let lost = end.unwrap_err();
    assert_eq!(text, "Halo dunia 🙂");
    assert!(lost.may_be_charged(), "what was written before is charged");
    assert_eq!((lost.code(), lost.request_id()), ("provider_busy", Some(request_id())));
    let sentence = lost.to_string();
    assert_eq!(sentence, "The answer was cut off. The model's maker is overloaded. bad line");
}

#[tokio::test]
async fn a_refusal_is_free_and_only_a_passing_one_is_tried_again() {
    use blance_wire::error::{ApiError, Code};
    let (stand, (http, pause, _)) = (Stand::new().await, http());
    let models = models(&stand, &http);
    let say = |code, after: Option<u64>| {
        let mut error = ApiError::new(code, "No.");
        error.after = after;
        move |_: &common::Seen| refused(&error)
    };
    // Final: one attempt.
    for code in [Code::BalanceExhausted, Code::InvalidApiKey, Code::ModelNotFound, Code::InvalidRequest] {
        stand.once(ASK, say(code, None));
        let lost = models.ask(&question()).await.err().unwrap();
        assert!(!lost.may_be_charged() && matches!(lost.why, Why::Refused(_)), "{}", lost.code());
    }
    assert_eq!(stand.seen(ASK).len(), 4);
    // Passing: again after the time the server names.
    stand.once(ASK, say(Code::ProviderBusy, Some(2)));
    stand.once(ASK, say(Code::RateLimited, Some(10)));
    stand.once(ASK, |_| streamed(answer_stream()));
    assert!(all(models.ask(&question()).await.unwrap()).await.1.is_ok());
    assert_eq!(pause.taken(), [Duration::from_secs(2), Duration::from_secs(10)]);
    // Too long for somebody who is watching.
    stand.once(ASK, say(Code::RateLimited, Some(45)));
    let lost = models.ask(&question()).await.err().unwrap();
    assert_eq!(lost.refused().unwrap().retry_after, Some(45));
    // Three attempts at most.
    let before = stand.seen(ASK).len();
    stand.on(ASK, say(Code::Busy, Some(1)));
    assert_eq!(models.ask(&question()).await.err().unwrap().code(), "busy");
    assert_eq!(stand.seen(ASK).len() - before, 3);
}

#[tokio::test]
async fn money_errors_say_so_with_their_amounts() {
    let (stand, (http, ..)) = (Stand::new().await, http());
    let body = r#"{"type":"error","error":{"type":"billing_error","message":"Your balance is Rp 1.200. This request could cost up to Rp 1.900.","details":{"error_code":"credit_balance_exhausted","needed_idr_micro":1900000000,"left_idr_micro":1200000000,"fitting_max_tokens":700}},"request_id":"req_0a1B2c3D4e5F6g7H"}"#;
    stand.on(ASK, move |_| text(402, "application/json", body));
    let lost = models(&stand, &http).ask(&question()).await.err().unwrap();
    assert_eq!((lost.kind(), lost.kind().exit_code()), (Kind::Money, 3));
    assert_eq!(lost.to_string(), "Your balance is Rp 1.200. This request could cost up to Rp 1.900.");
    let detail = &lost.refused().unwrap().detail;
    assert_eq!((detail.needed_idr_micro, detail.fitting_max_tokens), (Some(Micros::rupiah(1900)), Some(700)));
    assert_eq!(lost.request_id(), Some(request_id()));
}

#[tokio::test]
async fn a_question_that_found_no_connection_goes_out_again() {
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let origin = Origin::parse(&format!("http://127.0.0.1:{port}")).unwrap();
    let (http, pause, _) = http();
    let lost = Models::new(&http, &origin, &origin, secret(KEY)).ask(&question()).await.err().unwrap();
    assert!(matches!(lost.why, Why::NotSent(Error::Unreachable(_))) && !lost.may_be_charged());
    assert_eq!(pause.taken().len(), 2);
}

#[tokio::test]
async fn silence_and_endless_streams_come_to_an_end() {
    let limits = Limits {
        silence: Duration::from_millis(60),
        first_byte: Duration::from_millis(400),
        whole_answer: Duration::from_millis(250),
        ..Limits::default()
    };
    let (stand, (http, ..)) = (Stand::new().await, http_with(limits));
    let models = models(&stand, &http);
    stand.once(ASK, |_| hang(EVENTS, answer_stream().split("event: content_block_stop").next().unwrap().to_owned()));
    let (text, end) = all(models.ask(&question()).await.unwrap()).await;
    assert_eq!(text, "Halo dunia 🙂");
    assert!(matches!(end.unwrap_err().why, Why::Broken(Error::Timeout(_))));
    // Pings alone keep a connection, but not for ever.
    stand.once(ASK, |_| endless(EVENTS, "event: ping\ndata: {\"type\": \"ping\"}\n\n"));
    let (_, end) = all(models.ask(&question()).await.unwrap()).await;
    assert!(end.is_err());
}

#[tokio::test]
async fn an_answer_without_a_limit_is_stopped_at_ours() {
    let (stand, (http, ..)) = (Stand::new().await, http());
    let models = models(&stand, &http);
    static LONG: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
        let words = "x".repeat(500_000);
        format!("data: {{\"type\":\"content_block_delta\",\"delta\":{{\"text\":\"{words}\"}}}}\n\n")
    });
    stand.once(ASK, |_| endless(EVENTS, LONG.as_str()));
    let (text, end) = all(models.ask(&question()).await.unwrap()).await;
    assert!(text.len() <= 16 * 1024 * 1024);
    assert!(matches!(end.unwrap_err().why, Why::Broken(Error::TooLarge(_))));
    // One event that never ends.
    stand.once(ASK, |_| {
        endless(EVENTS, "data: xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx")
    });
    let short = Limits { whole_answer: Duration::from_millis(300), ..Limits::default() };
    let (http, ..) = http_with(short);
    let answer = Models::new(&http, &stand.origin(), &stand.api(), secret(KEY)).ask(&question()).await.unwrap();
    assert!(all(answer).await.1.is_err());
}

#[tokio::test]
async fn escape_sequences_never_reach_the_caller_even_cut_in_two() {
    let (stand, (http, ..)) = (Stand::new().await, http());
    let mut body =
        "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"model\":\"\\u001b[2Jbad\"}}\n\n"
            .to_owned();
    for piece in ["a\u{1b}", "]52;c;ZXZpbA==", "\u{7}b", "\u{1b}[", "2J\u{202e}c"] {
        let delta = serde_json::json!({"type": "content_block_delta", "delta": {"text": piece}});
        body.push_str(&format!("data: {delta}\n\n"));
    }
    body.push_str("data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"\\u001b[31mbad\"}}\n\ndata: {\"type\":\"message_stop\"}\n\n");
    stand.on(ASK, move |_| text(200, EVENTS, body.clone()));
    let (text, end) = all(models(&stand, &http).ask(&question()).await.unwrap()).await;
    assert_eq!(text, "abc");
    let end = end.unwrap();
    assert_eq!((end.model.as_str(), end.stop), ("bad", Stop::Other("bad".into())));
}

#[tokio::test]
async fn a_page_of_a_hotel_is_not_an_answer() {
    let (stand, (http, ..)) = (Stand::new().await, http());
    stand.on(ASK, |_| text(200, "text/html", "<html>Please sign in</html>"));
    let lost = models(&stand, &http).ask(&question()).await.err().unwrap();
    assert!(matches!(lost.why, Why::Broken(Error::Unexpected { .. })));
    assert_eq!(stand.seen(ASK).len(), 1);
    stand.on(ASK, |_| text(200, EVENTS, "data: nonsense\n\n"));
    assert!(all(models(&stand, &http).ask(&question()).await.unwrap()).await.1.is_err());
}

#[tokio::test]
async fn dropping_an_answer_closes_the_connection() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = Origin::parse(&format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port())).unwrap();
    let server = tokio::spawn(async move {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut buffer = [0u8; 8192];
        assert!(stream.read(&mut buffer).await.unwrap() > 0);
        let begin = answer_stream().split("event: content_block_stop").next().unwrap().to_owned();
        let answer = format!("HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\n\r\n{begin}");
        stream.write_all(answer.as_bytes()).await.unwrap();
        // Returns when the other side has gone, and fails the test when it stays.
        let end = tokio::time::timeout(Duration::from_secs(5), async {
            while matches!(stream.read(&mut buffer).await, Ok(count) if count > 0) {}
        });
        end.await.expect("the connection must be closed");
    });
    let (http, ..) = http();
    let mut answer = Models::new(&http, &origin, &origin, secret(KEY)).ask(&question()).await.unwrap();
    assert_eq!(answer.next().await.unwrap(), Some(Part::Text("Halo ".into())));
    drop(answer);
    server.await.unwrap();
}

#[tokio::test]
async fn the_cost_can_be_asked_before_and_the_models_be_listed() {
    let (stand, (http, ..)) = (Stand::new().await, http());
    let models = models(&stand, &http);
    let card = facts::card("m", &[Endpoint::Messages], "x");
    stand.once("POST /v1/messages/count_tokens", |_| json(200, &serde_json::json!({"input_tokens": 1000})));
    let preview = models.preview(&question(), &card).await.unwrap();
    // The maker's count, 5 % and its framing, as the server holds it.
    assert_eq!((preview.counted, preview.input_tokens), (Some(1000), 1000 + 50 + 1024));
    assert_eq!(preview.at_most, Micros::new(2074 * 48_900 + 1024 * 244_500));
    let seen = &stand.seen("POST /v1/messages/count_tokens")[0];
    assert!(seen.json().get("max_tokens").is_none());
    // A model that nobody can count.
    stand.once("POST /v1/messages/count_tokens", |_| common::error(&ApiError::new(Code::InvalidRequest)));
    let preview = models.preview(&question(), &card).await.unwrap();
    assert!(preview.counted.is_none() && preview.input_tokens > 1024 && preview.input_tokens < 1300);
    stand.once("POST /v1/messages/count_tokens", |_| common::error(&ApiError::new(Code::InvalidApiKey)));
    assert!(models.preview(&question(), &card).await.is_err());

    let list = blance_wire::models::list_body(&[blance_wire::models::Card {
        id: "m".into(),
        display_name: "M".into(),
        owned_by: "x".into(),
        created_at: facts::now(),
        context_tokens: 5,
        max_output: 6,
    }]);
    stand.on("GET /v1/models", move |_| text(200, "application/json", list.clone()));
    let found = models.list().await.unwrap();
    assert_eq!((found[0].id.as_str(), found[0].context_tokens, found[0].max_output_tokens), ("m", 5, 6));
}

fn account(stand: &Stand, http: &Http) -> Account {
    Account::new(http, &stand.origin(), secret(TOKEN))
}

async fn lost_after(stand: &Stand, http: &Http, with_id: bool) -> Box<Lost> {
    let begin = answer_stream().split("event: content_block_stop").next().unwrap().to_owned();
    stand.once(ASK, move |_| {
        let mut response = cut(EVENTS, begin.clone());
        if with_id {
            response.headers_mut().insert("x-request-id", REQUEST.parse().unwrap());
        }
        response
    });
    all(models(stand, http).ask(&question()).await.unwrap()).await.1.unwrap_err()
}

#[tokio::test]
async fn a_lost_answer_is_looked_up_until_it_is_settled() {
    let (stand, (http, pause, _)) = (Stand::new().await, http());
    let lost = lost_after(&stand, &http, true).await;
    let receipt = format!("GET /api/v1/requests/{REQUEST}");
    stand.once(&receipt, |_| common::error(&ApiError::new(Code::NotFound)));
    stand.once(&receipt, |_| json(200, &facts::receipt(REQUEST, RequestState::Running)));
    stand.once(&receipt, |_| json(200, &facts::receipt(REQUEST, RequestState::Left)));
    let Cost::Known(found) = cost_of(&account(&stand, &http), &lost).await.unwrap() else { panic!() };
    assert_eq!(found.request.cost_idr_micro, Micros::new(5_995_140));
    assert_eq!(pause.taken().len(), 2);
    assert_eq!(stand.seen(ASK).len(), 1, "the question itself was not sent again");

    stand.on(&receipt, |_| json(200, &facts::receipt(REQUEST, RequestState::Running)));
    assert_eq!(cost_of(&account(&stand, &http), &lost).await.unwrap(), Cost::StillRunning);
    let waited: Duration = pause.taken().iter().sum();
    assert!(waited < Duration::from_secs(70));
}

#[tokio::test]
async fn a_wait_that_is_given_up_loses_no_word() {
    let (stand, (http, ..)) = (Stand::new().await, http());
    stand.on(ASK, |_| streamed(answer_stream()));
    let mut answer = models(&stand, &http).ask(&question()).await.unwrap();
    let mut text = String::new();
    // As a program does that listens for the Stop key at the same time.
    loop {
        tokio::select! {
            biased;
            () = tokio::task::yield_now() => {}
            part = answer.next() => match part.unwrap() {
                Some(Part::Text(piece)) => text.push_str(&piece),
                Some(Part::Done(end)) => {
                    assert!(end.receipt.is_some());
                    break;
                }
                other => panic!("{other:?}"),
            },
        }
    }
    assert_eq!(text, "Halo dunia 🙂");
}

#[tokio::test]
async fn a_whole_answer_can_be_waited_for_and_thinking_is_kept_apart() {
    let (stand, (http, ..)) = (Stand::new().await, http());
    let thought = "event: content_block_delta\ndata: {\"type\":\"content_block_delta\",\"delta\":{\"type\":\"thinking_delta\",\"thinking\":\"hm\"}}\n\n";
    stand.on(ASK, move |_| streamed(format!("{thought}{}", answer_stream())));
    let models = models(&stand, &http);
    let mut answer = models.ask(&question()).await.unwrap();
    assert_eq!(answer.next().await.unwrap(), Some(Part::Thinking("hm".into())));
    let (text, end) = models.ask(&question()).await.unwrap().whole().await.unwrap();
    assert_eq!((text.as_str(), end.output_tokens), ("Halo dunia 🙂", 312));
    stand.on(ASK, |_| cut(EVENTS, answer_stream().split("event: message_delta").next().unwrap().to_owned()));
    let (text, lost) = models.ask(&question()).await.unwrap().whole().await.unwrap_err();
    assert!(text == "Halo dunia 🙂" && lost.may_be_charged(), "what arrived is given back");
}

#[tokio::test]
async fn the_bot_asks_for_a_telegram_user() {
    use blance_client::{Base, Inside};
    use blance_shapes::Ready;
    let (old, new, (http, ..)) = (Stand::new().await, Stand::new().await, http());
    old.on("GET /internal/ready", |_| json(200, &Ready { active: false }));
    new.on("GET /internal/ready", |_| json(200, &Ready { active: true }));
    let inside = |stand: &Stand| {
        let base = Base::inside(&format!("http://127.0.0.1:{}", stand.port)).unwrap();
        Inside::new(&http, base, secret("service-token"))
    };
    let servers = [inside(&old), inside(&new)];
    let active = Inside::active(&servers).await.unwrap();
    new.on(ASK, |_| streamed(answer_stream()));
    assert!(all(active.models(77).ask(&question()).await.unwrap()).await.1.is_ok());
    let seen = &new.seen(ASK)[0];
    assert_eq!((seen.header("x-blance-telegram-user"), seen.header("authorization")), ("77", "Bearer service-token"));
    new.on("GET /internal/telegram/users/77/balance", |_| json(200, &facts::balance()));
    assert_eq!(active.balance(77).await.unwrap(), facts::balance());
    let pause = format!("POST /internal/telegram/users/77/keys/{}/pause", key_id());
    new.on(&pause, |_| json(200, &facts::key("k")));
    assert_eq!(active.pause_key(77, key_id()).await.unwrap().key.name, "k");
    new.on("POST /internal/telegram/outbox/ack", |_| text(204, "text/plain", ""));
    active.ack(&blance_shapes::Ack::default()).await.unwrap();
    assert!(Inside::active(&servers[..1]).await.is_none());

    use blance_shapes::{LinkCheck, LinkClaim, LinkOffer, TelegramSettings, TelegramUser};
    let user = TelegramUser {
        link_id: "tgl_4Tz9QwErTyUiOp12".parse().unwrap(),
        linked: true,
        active: true,
        language: "id".into(),
        time_zone: "Asia/Jakarta".into(),
        model: None,
        key_id: Some(key_id()),
        cap_idr_micro: Micros::rupiah(25_000),
        cap_period: blance_shapes::CapPeriod::Month,
        spent_idr_micro: Micros::ZERO,
        notices: TelegramSettings::default(),
        blocked: false,
        waiting: Vec::new(),
    };
    let offer = LinkOffer {
        email_masked: "b***i@example.com".into(),
        cap_idr_micro: Micros::rupiah(25_000),
        cap_period: blance_shapes::CapPeriod::Month,
    };
    let (known, claimed, offered) = (user.clone(), user.clone(), offer.clone());
    new.on("GET /internal/telegram/users/77", move |_| json(200, &known));
    new.on("DELETE /internal/telegram/users/77", |_| text(204, "text/plain", ""));
    new.on("POST /internal/telegram/links/check", move |_| json(200, &offered));
    new.on("POST /internal/telegram/links", move |_| json(200, &claimed));
    new.on("GET /internal/telegram/users/77/usage", |_| json(200, &facts::usage("x")));
    new.on("GET /internal/telegram/users/77/keys", |_| json(200, &Page::whole(vec![facts::key("k")])));
    let cards = Page::whole(vec![facts::card("m-1", &[blance_shapes::Endpoint::Messages], "x")]);
    new.on("GET /internal/telegram/users/77/models", move |_| json(200, &cards));
    new.on(&pause.replace("/pause", "/resume"), |_| json(200, &facts::key("k")));
    let known = blance_shapes::Outgoing {
        id: "out_7Kq2mZ0aBcDeFgHi".parse().unwrap(),
        telegram_user_id: Some(77),
        language: "id".into(),
        notice: blance_shapes::Notice::LowBalance { balance_idr_micro: Micros::rupiah(18_400) },
        silent: false,
        at: blance_common::Ms::new(1),
    };
    let mut newer = serde_json::to_value(&known).unwrap();
    newer["notice"]["kind"] = "of_a_newer_server".into();
    let list = Page::whole(vec![newer, serde_json::to_value(&known).unwrap()]);
    new.on("GET /internal/telegram/outbox", move |_| json(200, &list));
    let check = LinkCheck { code: "c".into(), telegram_user_id: 77 };
    assert_eq!(active.check_link(&check).await.unwrap(), offer);
    let claim = LinkClaim {
        code: "c".into(),
        telegram_user_id: 77,
        name: "Budi".into(),
        username: None,
        language: "id".into(),
    };
    assert_eq!(active.claim_link(&claim).await.unwrap(), user);
    assert_eq!(active.user(77).await.unwrap(), user);
    let query =
        blance_client::UsageQuery { from: "2026-12-01".into(), to: "2026-12-24".into(), by: blance_client::By::Model };
    assert_eq!(active.usage(77, &query).await.unwrap(), facts::usage("x"));
    let asked = &new.seen("GET /internal/telegram/users/77/usage")[0].query;
    assert_eq!(asked, "from=2026-12-01&to=2026-12-24&group_by=model");
    assert_eq!(active.keys(77).await.unwrap().len(), 1);
    active.resume_key(77, key_id()).await.unwrap();
    active.unlink(77).await.unwrap();
    assert_eq!(active.outbox("customer", 200, 20).await.unwrap(), [known], "an unknown kind holds up nobody");
    assert_eq!(new.seen("GET /internal/telegram/outbox")[0].query, "bot=customer&wait=25&limit=20");

    use blance_shapes::{BotFacts, BotHere, GuestChange};
    let told = BotFacts { brand: "Toko".into(), support_email: String::new(), ops_url: "https://ops.example".into() };
    let answer = told.clone();
    new.on("POST /internal/telegram/bot", move |_| json(200, &answer));
    let here = BotHere { bot: "customer".into(), username: "toko_bot".into() };
    assert_eq!(active.hello(&here).await.unwrap(), told);
    let changed = user.clone();
    new.on("PATCH /internal/telegram/users/77", move |_| json(200, &changed));
    let change = GuestChange { language: Some("en".into()), ..GuestChange::default() };
    assert_eq!(active.change_user(77, &change).await.unwrap(), user);
    new.on("POST /internal/telegram/users/77/back", |_| text(204, "text/plain", ""));
    active.came_back(77).await.unwrap();
    assert_eq!(active.cards(77).await.unwrap()[0].id, "m-1");
}

/// Our server never sends 502, 504 or 520 to 527 (20-relay 5.8), and its other errors carry a code or a number. So such a
/// page comes from something between, which may have passed the question on.
#[tokio::test]
async fn a_page_of_a_proxy_may_have_been_charged_and_is_not_sent_again() {
    let (stand, (http, pause, _)) = (Stand::new().await, http());
    for status in [500, 502, 503, 504, 524] {
        let before = stand.seen(ASK).len();
        stand.on(ASK, move |_| text(status, "text/html", "<html>gateway</html>"));
        let lost = models(&stand, &http).ask(&question()).await.err().unwrap();
        assert_eq!(stand.seen(ASK).len() - before, 1, "{status}");
        assert!(lost.may_be_charged() && matches!(lost.why, Why::Broken(Error::Refused(_))), "{status}");
        assert_eq!(cost_of(&account(&stand, &http), &lost).await.unwrap(), Cost::Unknown, "{status}");
        assert_eq!(lost.kind(), Kind::Network);
    }
    // The same status with our number on it is an error of ours, which costs nothing.
    stand.on(ASK, |_| {
        let mut response = text(503, "text/plain", "");
        response.headers_mut().insert("x-request-id", REQUEST.parse().unwrap());
        response
    });
    let lost = models(&stand, &http).ask(&question()).await.err().unwrap();
    assert!(!lost.may_be_charged());
    assert_eq!(pause.taken().len(), 2, "and is tried again");
}

/// Several copies of a program share one key. A request with the same key, model and time can belong to another one.
#[tokio::test]
async fn without_its_number_no_request_is_taken_for_ours() {
    let (stand, (http, ..)) = (Stand::new().await, http());
    let lost = lost_after(&stand, &http, false).await;
    assert_eq!(lost.request, None);
    stand.on("GET /api/v1/requests", |_| json(200, &Page::whole(vec![facts::row(REQUEST, RequestState::Left, "k")])));
    assert_eq!(cost_of(&account(&stand, &http), &lost).await.unwrap(), Cost::Unknown);
}

/// The answer is complete, and then the server floods instead of sending the receipt.
#[tokio::test]
async fn a_flood_after_the_end_does_not_hold_the_answer_back() {
    let (stand, (http, ..)) = (Stand::new().await, http());
    stand.on(ASK, |_| {
        use futures_util::StreamExt;
        let begin = answer_stream().split("event: blance_receipt").next().unwrap().to_owned();
        let first = futures_util::stream::iter([Ok::<_, std::io::Error>(axum::body::Bytes::from(begin))]);
        let flood = axum::body::Bytes::from(": x\n".repeat(16 * 1024));
        text(200, EVENTS, axum::body::Body::from_stream(first.chain(futures_util::stream::repeat(flood).map(Ok))))
    });
    let begin = Instant::now();
    let whole = models(&stand, &http).ask(&question()).await.unwrap().whole().await;
    let took = begin.elapsed();
    assert!(whole.is_ok());
    assert!(took < Duration::from_millis(1500), "the limit for the receipt is 300 ms, it took {took:?}");
}
