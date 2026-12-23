use std::time::Duration;

use blance_testkit::{Answer, ApiError, Chunks, End, Gate, MockModel, plain_client};
use bytes::Bytes;
use serde_json::{Value, json};
use tokio::time::Instant;

use crate::model_answers::events;
use crate::model_checks::{ask, chat, message, response};

const TEXT: &str = "Halo dunia, ini adalah \u{1f642} jawaban panjang.";

async fn start_stream(model: &MockModel, path: &str, body: Value) -> reqwest::Response {
    let mut body = body;
    body["stream"] = true.into();
    let post = plain_client().post(format!("{}{path}", model.url())).bearer_auth(model.key());
    post.header("anthropic-version", "2023-06-01").json(&body).send().await.unwrap()
}

/// Reads to the end. The flag says whether the connection broke.
async fn read(mut answer: reqwest::Response) -> (Vec<Bytes>, bool) {
    let mut chunks = Vec::new();
    loop {
        match answer.chunk().await {
            Ok(Some(chunk)) => chunks.push(chunk),
            Ok(None) => return (chunks, false),
            Err(_) => return (chunks, true),
        }
    }
}

fn text(chunks: &[Bytes]) -> String {
    String::from_utf8(chunks.concat()).unwrap()
}

const PATHS: [&str; 3] = ["/v1/messages", "/v1/chat/completions", "/v1/responses"];

fn body(path: &str) -> Value {
    match path {
        "/v1/messages" => message(),
        "/v1/responses" => response(),
        _ => chat(),
    }
}

#[tokio::test]
async fn any_cut_of_the_bytes_gives_the_same_stream() {
    for tls in [false, true] {
        let model = if tls { MockModel::builder().tls().start().await } else { MockModel::start().await };
        for path in PATHS {
            model.always(Answer::text(TEXT));
            let (whole, broken) = read(start_stream(&model, path, body(path)).await).await;
            assert!(!broken);
            let clean = |text: String| {
                // Numbers of requests differ from call to call.
                let digits = |c: char| c.is_ascii_digit();
                text.split("mock").map(|part| part.trim_start_matches(digits).to_owned()).collect::<Vec<_>>()
            };
            let whole = clean(text(&whole));
            for chunks in [Chunks::Every(1), Chunks::Every(7), Chunks::Random { seed: 3, most: 40 }] {
                model.always(Answer::text(TEXT).chunks(chunks));
                let (parts, broken) = read(start_stream(&model, path, body(path)).await).await;
                assert!(!broken);
                assert_eq!(clean(text(&parts)), whole, "{path} {chunks:?}");
                if !tls && chunks == Chunks::Every(7) {
                    assert!(parts.iter().filter(|part| part.len() == 7).count() > parts.len() / 2, "{path}");
                }
            }
            model.always(Answer::text(TEXT).crlf());
            let (parts, _) = read(start_stream(&model, path, body(path)).await).await;
            assert_eq!(clean(text(&parts).replace("\r\n", "\n")), whole);
            assert_eq!(text(&parts).matches('\n').count(), text(&parts).matches("\r\n").count());
        }
    }
}

#[tokio::test]
async fn a_stream_can_be_cut_ended_or_failed_after_every_event() {
    let model = MockModel::builder().tls().start().await;
    let plain = MockModel::start().await;
    for path in PATHS {
        model.always(Answer::text("satu dua"));
        let all = events(&text(&read(start_stream(&model, path, body(path)).await).await.0));
        for at in 0..=all.len() {
            for model in [&model, &plain] {
                model.next(Answer::text("satu dua").cut_after(at));
                let (parts, broken) = read(start_stream(model, path, body(path)).await).await;
                assert!(broken, "{path}: the connection breaks after {at} events");
                let got = if parts.is_empty() { 0 } else { events(&text(&parts)).len() };
                assert_eq!(got, at, "{path}: everything before the break arrives");
                assert_eq!(model.last().ended().await, End::Broken);
            }
            plain.next(Answer::text("satu dua").end_after(at));
            let (parts, broken) = read(start_stream(&plain, path, body(path)).await).await;
            assert!(!broken);
            assert_eq!(if parts.is_empty() { 0 } else { events(&text(&parts)).len() }, at);

            plain.next(Answer::text("satu dua").error_after(at, ApiError::overloaded().code("busy")));
            let (parts, broken) = read(start_stream(&plain, path, body(path)).await).await;
            let got = events(&text(&parts));
            assert!(!broken && got.len() == at + 1);
            let last = &got[at];
            match path {
                "/v1/messages" => {
                    assert_eq!((&last["type"], &last["error"]["type"]), (&json!("error"), &json!("overloaded_error")));
                }
                "/v1/responses" => {
                    assert_eq!((&last["type"], &last["sequence_number"]), (&json!("response.failed"), &json!(at)));
                    assert_eq!(last["response"]["error"], json!({"code": "busy", "message": "Overloaded"}));
                    assert_eq!(
                        (&last["response"]["status"], &last["response"]["usage"]),
                        (&json!("failed"), &Value::Null)
                    );
                }
                _ => assert_eq!(last["error"]["message"], "Overloaded"),
            }
        }
    }
    plain.next(Answer::text("x").error_after(2, ApiError::internal().as_bare_event()));
    let got = events(&text(&read(start_stream(&plain, PATHS[2], response()).await).await.0));
    assert_eq!((&got[2]["type"], &got[2]["code"]), (&json!("error"), &json!("server_error")));
}

#[tokio::test]
async fn a_connection_can_break_at_a_byte_also_without_a_stream() {
    let model = MockModel::start().await;
    for at in [0, 1, 57, 300] {
        model.next(Answer::text(TEXT).cut_at_byte(at));
        let (parts, broken) = read(start_stream(&model, PATHS[0], message()).await).await;
        assert!(broken && parts.concat().len() == at);
        model.next(Answer::text(TEXT).cut_at_byte(at));
        let post = plain_client().post(format!("{}/v1/messages", model.url())).bearer_auth(model.key());
        let answer = post.header("anthropic-version", "2023-06-01").json(&message()).send().await.unwrap();
        assert_eq!(answer.status(), 200);
        let (parts, broken) = read(answer).await;
        assert!(broken && parts.concat().len() == at);
    }
}

#[tokio::test]
async fn pauses_gates_and_hangs_happen_where_they_are_ordered() {
    let model = MockModel::start().await;
    let ms = Duration::from_millis;
    // The status waits.
    let start = Instant::now();
    model.next(Answer::text("x").status_after(ms(40)));
    assert_eq!(ask(&model, PATHS[0], &message()).await.0, 200);
    assert!(start.elapsed() >= ms(40));
    let gate = Gate::new();
    model.next(Answer::error(ApiError::overloaded()).status_at(&gate));
    let body = message();
    let (status, ()) = tokio::join!(ask(&model, PATHS[0], &body), async {
        gate.reached().await;
        assert_eq!(model.last().status(), None);
        gate.open();
    });
    assert_eq!(status.0, 529);
    // Every event waits.
    let start = Instant::now();
    model.next(Answer::text("a b").gap(ms(10)));
    read(start_stream(&model, PATHS[0], message()).await).await;
    assert!(start.elapsed() >= ms(80));
    // The test decides when it goes on.
    let gate = Gate::new();
    model.next(Answer::text("a b").gate_after(3, &gate).pause_after(4, ms(5)));
    let mut answer = start_stream(&model, PATHS[0], message()).await;
    gate.reached().await;
    let mut got = Vec::new();
    while text(&got).matches("\n\n").count() < 3 {
        got.push(answer.chunk().await.unwrap().unwrap());
    }
    assert!(tokio::time::timeout(ms(30), answer.chunk()).await.is_err(), "nothing comes while the gate is closed");
    gate.open();
    let (rest, broken) = read(answer).await;
    assert!(!broken && text(&rest).contains("message_stop"));
    // Never goes on.
    model.next(Answer::text("a b").hang_after(2));
    let mut answer = start_stream(&model, PATHS[0], message()).await;
    while tokio::time::timeout(ms(50), answer.chunk()).await.is_ok() {}
    assert_eq!(model.last().end(), End::Running);
}

#[tokio::test]
async fn answers_that_are_none() {
    let model = MockModel::start().await;
    let send = || {
        let post = plain_client().post(format!("{}/v1/messages", model.url())).bearer_auth(model.key());
        post.header("anthropic-version", "2023-06-01").json(&message()).send()
    };
    model.next(Answer::lost());
    assert!(send().await.is_err());
    model.next(Answer::redirect(307, "https://elsewhere.example/v1/messages"));
    let answer = send().await.unwrap();
    assert_eq!(
        (answer.status().as_u16(), &answer.headers()["location"]),
        (307, &"https://elsewhere.example/v1/messages".parse().unwrap())
    );
    for status in [502, 504, 520, 524, 527] {
        model.next(Answer::edge_page(status));
        let answer = send().await.unwrap();
        assert_eq!(
            (answer.status().as_u16(), answer.headers()["content-type"].to_str().unwrap()),
            (status, "text/html; charset=UTF-8")
        );
        assert!(answer.text().await.unwrap().contains("Ray ID"));
    }
    model.next(Answer::raw(200, "application/json", "{\"half\":").header("x-own", "1"));
    let answer = send().await.unwrap();
    assert_eq!((&answer.headers()["x-own"], answer.content_length()), (&"1".parse().unwrap(), Some(8)));
    model.next(Answer::hang());
    assert!(tokio::time::timeout(Duration::from_millis(50), send()).await.is_err());
}

#[tokio::test]
async fn long_answers_and_a_final_event_of_many_megabytes() {
    let model = MockModel::start().await;
    model.next(Answer::long(20_000).ignoring_the_limit());
    let (parts, _) = read(start_stream(&model, PATHS[1], chat()).await).await;
    assert_eq!(text(&parts).matches("\"content\":\"word \"").count(), 20_000);
    for path in PATHS {
        model.next(Answer::text("x").final_event_of(6 << 20));
        let mut ask = body(path);
        if path == PATHS[1] {
            ask["stream_options"] = json!({"include_usage": true});
        }
        let (parts, broken) = read(start_stream(&model, path, ask).await).await;
        let got = events(&text(&parts));
        let largest = got.iter().map(|event| event.to_string().len()).max().unwrap();
        assert!(!broken && largest > 6 << 20, "{path}: {largest}");
        assert_eq!(model.last().bytes_sent(), parts.iter().map(|part| part.len() as u64).sum::<u64>());
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_hundred_streams_at_once_over_two_connections() {
    let model = MockModel::builder().tls().start().await;
    model.always(Answer::text(TEXT).chunks(Chunks::Random { seed: 1, most: 90 }));
    let clients = [plain_client(), plain_client()];
    for client in &clients {
        // Only a client that has a connection knows that it can share it.
        client.head(format!("{}/api/hello", model.url())).send().await.unwrap();
    }
    let ask = |number: usize| {
        let mut body = message();
        body["stream"] = true.into();
        let post = clients[number % 2].post(format!("{}/v1/messages", model.url())).bearer_auth(model.key());
        let send = post.header("anthropic-version", "2023-06-01").json(&body).send();
        tokio::spawn(async move { read(send.await.unwrap()).await })
    };
    let all: Vec<_> = (0..200).map(ask).collect();
    for one in all {
        let (parts, broken) = one.await.unwrap();
        assert!(!broken && text(&parts).contains("message_stop"));
    }
    assert_eq!((model.paid_calls(), model.refused().len()), (200, 0));
    assert_eq!(model.connections_opened(), 2);
}
