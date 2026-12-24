//! Chat clients with Claude models, and Claude Code with OpenAI models: both ways, with tools and pictures, as a stream
//! and in one piece (E17).

use blance_testkit::{Answer, ApiError, Endpoint, MockModel, OWNER_HEADERS};
use serde_json::{Value, json};

use crate::world::{PATIENCE, RP, Shop, Told, chat, message, streamed};

const CHAT: &str = "/v1/chat/completions";
const MESSAGES: &str = "/v1/messages";
const PICTURE: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGP4z8AAAAMBAQDJ/pLvAAAAAElFTkSuQmCC";

/// What a Chat client reads from a stream: text, tool calls, reason, numbers.
fn collect_chat(told: &Told) -> (String, Vec<(String, String)>, String, Value) {
    let (mut text, mut tools, mut reason, mut usage) = (String::new(), Vec::new(), String::new(), Value::Null);
    for (_, event) in told.events() {
        if event["usage"].is_object() {
            usage = event["usage"].clone();
        }
        let Some(choice) = event["choices"].get(0) else { continue };
        text.push_str(choice["delta"]["content"].as_str().unwrap_or_default());
        for call in choice["delta"]["tool_calls"].as_array().into_iter().flatten() {
            let at = usize::try_from(call["index"].as_u64().unwrap()).unwrap();
            if at == tools.len() {
                tools.push((call["function"]["name"].as_str().unwrap().to_owned(), String::new()));
            }
            tools[at].1.push_str(call["function"]["arguments"].as_str().unwrap_or_default());
        }
        if let Some(why) = choice["finish_reason"].as_str() {
            reason = why.to_owned();
        }
    }
    (text, tools, reason, usage)
}

fn weather() -> Value {
    json!({"type": "object", "properties": {"zone": {"type": "string"}, "city": {"type": "string"}}, "required": ["city"]})
}

#[tokio::test]
async fn e17_a_chat_client_talks_to_a_claude_model() {
    let shop = Shop::open().await;
    let mut body = chat("m-1", "halo");
    body["messages"] = json!([
        {"role": "system", "content": "Be brief."},
        {"role": "user", "content": [
            {"type": "text", "text": "Apa ini?"},
            {"type": "image_url", "image_url": {"url": format!("data:image/png;base64,{PICTURE}")}},
        ]},
    ]);
    body["tools"] = json!([{"type": "function", "function": {"name": "weather", "parameters": weather()}}]);
    for stream in [false, true] {
        shop.maker.next(Answer::text("satu dua ").and_tool("weather", r#"{"zone":"WIB","city":"Jakarta"}"#).think(30));
        let mut sent = if stream { streamed(body.clone()) } else { body.clone() };
        if stream {
            sent["stream_options"] = json!({"include_usage": true});
        }
        let told = shop.ask(CHAT, &sent).await;
        assert_eq!((told.status, told.broken), (200, false), "{}", told.text);
        let call = shop.maker.last();
        assert_eq!((call.path.as_str(), call.header("anthropic-version").as_deref()), (MESSAGES, Some("2026-10-21")));
        assert_eq!(call.header("x-api-key").as_deref(), Some(shop.maker.key()));
        let asked = call.json();
        assert_eq!(
            (asked["stream"].as_bool(), asked["max_tokens"].as_u64()),
            (Some(true), Some(100)),
            "always a stream"
        );
        assert_eq!(asked["messages"][0]["content"][1]["source"]["data"], PICTURE);
        assert!(call.text().contains(&weather().to_string()), "a schema keeps the order of its fields");
        assert!(asked["metadata"]["user_id"].is_string());

        let (text, tools, reason, usage) = if stream {
            collect_chat(&told)
        } else {
            let answer = told.json();
            let message = &answer["choices"][0]["message"];
            let tool = &message["tool_calls"][0]["function"];
            let tool = (tool["name"].as_str().unwrap().to_owned(), tool["arguments"].as_str().unwrap().to_owned());
            assert_eq!((answer["object"].as_str(), answer["model"].as_str()), (Some("chat.completion"), Some("m-1")));
            let reason = answer["choices"][0]["finish_reason"].as_str().unwrap().to_owned();
            (message["content"].as_str().unwrap().to_owned(), vec![tool], reason, answer["usage"].clone())
        };
        assert_eq!((text.trim(), reason.as_str()), ("satu dua", "tool_calls"));
        assert_eq!(tools, [("weather".to_owned(), r#"{"zone":"WIB","city":"Jakarta"}"#.to_owned())]);
        let row = shop.world.row(told.id).await;
        assert_eq!(usage["prompt_tokens"].as_i64(), Some(row.input), "{usage}");
        assert_eq!(usage["completion_tokens"].as_i64(), Some(row.output));
        assert_eq!((row.state.as_str(), row.endpoint.as_str(), row.streamed), ("ok", "chat", stream));
        assert!(row.output > 30 && row.cost == RP(row.input + row.output), "{row:?}");
    }
    assert!(shop.maker.refused().is_empty(), "{:?}", shop.maker.refused());
    shop.world.is_clean().await;
}

#[tokio::test]
async fn e17_a_messages_client_talks_to_an_openai_model() {
    let shop = Shop::openai().await;
    let mut body = message("m-1", "halo");
    body["system"] = json!("Be brief.");
    body["messages"] = json!([{"role": "user", "content": [
        {"type": "text", "text": "Apa ini?"},
        {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": PICTURE}},
    ]}]);
    body["tools"] = json!([{"name": "weather", "input_schema": weather()}]);
    for stream in [false, true] {
        shop.maker.next(Answer::text("satu dua ").and_tool("weather", r#"{"zone":"WIB","city":"Jakarta"}"#).think(30));
        let sent = if stream { streamed(body.clone()) } else { body.clone() };
        let told = shop.ask(MESSAGES, &sent).await;
        assert_eq!((told.status, told.broken), (200, false), "{}", told.text);
        let call = shop.maker.last();
        assert_eq!((call.path.as_str(), call.header("anthropic-version")), ("/v1/responses", None));
        let asked = call.json();
        assert_eq!((asked["stream"].as_bool(), asked["store"].as_bool()), (Some(true), Some(false)));
        assert_eq!(asked["max_output_tokens"], 100);
        assert!(call.text().contains(&weather().to_string()));
        let row = shop.world.row(told.id).await;
        if stream {
            let events = told.events();
            assert_eq!((events[0].0.as_str(), events.last().unwrap().0.as_str()), ("message_start", "message_stop"));
            let pick = |kind: &str, field: &str| -> String {
                let deltas = events.iter().map(|(_, event)| &event["delta"]).filter(|delta| delta["type"] == kind);
                deltas.map(|delta| delta[field].as_str().unwrap()).collect()
            };
            assert_eq!(pick("text_delta", "text").trim(), "satu dua");
            assert_eq!(pick("input_json_delta", "partial_json"), r#"{"zone":"WIB","city":"Jakarta"}"#);
            let end = events.iter().find(|(name, _)| name == "message_delta").unwrap();
            assert_eq!(end.1["delta"]["stop_reason"], "tool_use");
            assert_eq!(end.1["usage"]["output_tokens"].as_i64(), Some(row.output));
        } else {
            let answer = told.json();
            assert_eq!((answer["type"].as_str(), answer["model"].as_str()), (Some("message"), Some("m-1")));
            let content = answer["content"].as_array().unwrap();
            let tool = content.iter().find(|part| part["type"] == "tool_use").unwrap();
            assert_eq!(tool["input"].to_string(), r#"{"zone":"WIB","city":"Jakarta"}"#);
            assert_eq!(answer["usage"]["input_tokens"].as_i64(), Some(row.input));
        }
        assert_eq!((row.state.as_str(), row.endpoint.as_str()), ("ok", "messages"));
        assert!(row.output > 30 && row.cost == RP(row.input + row.output), "{row:?}");
    }
    assert!(shop.maker.refused().is_empty(), "{:?}", shop.maker.refused());
    shop.world.is_clean().await;
}

#[tokio::test]
async fn e17_a_file_is_counted_by_the_provider_before_anything_is_held() {
    let (shop, gpt) = (Shop::open().await, Shop::openai().await);
    let pdf = "JVBERi0xLjQK";
    let file = json!({"type": "file", "file": {"filename": "a.pdf", "file_data": format!("data:application/pdf;base64,{pdf}")}});
    let document =
        json!({"type": "document", "source": {"type": "base64", "media_type": "application/pdf", "data": pdf}});
    let (claude, count) = (["/v1/messages/count_tokens", "/v1/messages"], Endpoint::CountTokens);
    let (openai, count_input) = (["/v1/responses/input_tokens", "/v1/responses"], Endpoint::CountInput);
    for (shop, path, mut body, part, paths, counter) in [
        (&shop, CHAT, chat("m-1", "x"), file, claude, count.clone()),
        (&shop, MESSAGES, message("m-1", "x"), document.clone(), claude, count),
        (&gpt, MESSAGES, message("m-1", "x"), document, openai, count_input),
    ] {
        body["messages"][0]["content"] = json!([part, {"type": "text", "text": "Apa ini?"}]);
        shop.maker.forget();
        shop.maker.next_for(counter.clone(), Answer::count(90_000));
        let told = shop.ask(path, &body).await;
        assert_eq!(told.status, 200, "{}", told.text);
        let asked: Vec<String> = shop.maker.seen().iter().map(|call| call.path.clone()).collect();
        assert_eq!(asked, paths);
        assert!(shop.maker.last().text().contains(pdf));
        assert_eq!(
            shop.world.row(told.id).await.hold_first,
            RP(94_500 + 1_024 + 100),
            "the count, 5 % more, and the frame"
        );

        // Without the count nobody knows what a file costs, so nothing is sent.
        shop.maker.forget();
        shop.maker.next_for(counter.clone(), Answer::error(ApiError::internal()));
        let told = shop.ask(path, &body).await;
        assert_eq!(
            (told.status, told.code().as_str(), shop.maker.paid_calls()),
            (503, "model_unavailable", 0),
            "{}",
            told.text
        );
        // What the counter says about the file itself, the customer may read.
        shop.maker.next_for(counter.clone(), Answer::error(ApiError::invalid("The PDF specified was not valid.")));
        let told = shop.ask(path, &body).await;
        assert_eq!((told.status, shop.maker.paid_calls()), (400, 0));
        assert!(told.message().contains("The PDF specified was not valid."), "{}", told.text);
        shop.world.is_clean().await;
    }
    assert!(shop.maker.refused().is_empty() && gpt.maker.refused().is_empty(), "{:?}", gpt.maker.refused());
}

#[tokio::test]
async fn e17_errors_and_endings_are_in_the_language_of_the_client() {
    for (is_openai, path, body) in [(false, CHAT, chat("m-1", "halo")), (true, MESSAGES, message("m-1", "halo"))] {
        let shop = if is_openai { Shop::openai().await } else { Shop::open().await };
        let mut errors = vec![
            ApiError::rate_limited(3),
            ApiError::internal(),
            ApiError::prompt_too_long(),
            ApiError::unprocessable(),
        ];
        errors.extend(ApiError::account_list().into_iter().take(1));
        for error in errors {
            shop.maker.next(Answer::error(error.clone()));
            let told = shop.ask(path, &body).await;
            assert!(told.status >= 400, "{}", told.text);
            let is_anthropic = told.json()["type"] == "error";
            assert_eq!(is_anthropic, path == MESSAGES, "{}", told.text);
            assert!(!told.text.contains("Owner") && !told.text.contains("Maker One"));
            for (name, _) in OWNER_HEADERS {
                assert!(!told.headers.contains_key(*name));
            }
            shop.world.db.later(std::time::Duration::from_secs(16 * 60));
            blance_testkit::eventually(PATIENCE, async || shop.world.relay.health().providers[0].closed.is_none())
                .await;
        }
        // In the middle of a stream.
        shop.maker.next(Answer::text("satu dua tiga empat").cut_after(6));
        let told = shop.ask(path, &streamed(body.clone())).await;
        assert!(!told.broken && told.text.contains("What had arrived until then is charged."), "{}", told.text);
        assert!(!told.text.contains("[DONE]") && !told.text.contains("message_stop"));
        assert_eq!(shop.world.row(told.id).await.state, "cut");
        // And an answer in one piece, which core collects from a stream.
        shop.maker.next(Answer::text("satu dua tiga empat").cut_after(6));
        let told = shop.ask(path, &body).await;
        assert_eq!((told.status, told.code().as_str()), (503, "provider_unreachable"), "{}", told.text);
        // The limit was reached.
        shop.maker.next(Answer::long(500));
        let told = shop.ask(path, &body).await;
        let answer = told.json();
        let reason = answer.pointer("/choices/0/finish_reason").or(answer.pointer("/stop_reason")).unwrap();
        assert_eq!(reason, if is_openai { "max_tokens" } else { "length" });
        shop.world.is_clean().await;
    }
}

#[tokio::test]
async fn relay_5_3_a_long_conversation_is_converted_like_a_short_one() {
    // Longer than what the threads that serve everybody convert themselves.
    let long = "kata ".repeat(40_000);
    for (is_openai, path, body) in [(false, CHAT, chat("m-1", &long)), (true, MESSAGES, message("m-1", &long))] {
        let shop = if is_openai { Shop::openai().await } else { Shop::open().await };
        let told = shop.ask(path, &body).await;
        assert_eq!(told.status, 200, "{}", told.text);
        assert!(shop.maker.last().text().contains(&long), "every word arrives");
        assert!(shop.world.row(told.id).await.hold_first > RP(200_000));
        assert!(shop.maker.refused().is_empty(), "{:?}", shop.maker.refused());
        shop.world.is_clean().await;
    }
}

#[tokio::test]
async fn relay_5_2_a_limit_above_the_models_is_lowered_only_when_converting() {
    let shop = Shop::open().await;
    let mut body = chat("m-1", "halo");
    body["max_completion_tokens"] = json!(1_000_000);
    body["logit_bias"] = json!({});
    body["metadata"] = json!({"team": "a"});
    let told = shop.ask(CHAT, &body).await;
    assert_eq!((told.status, told.header("x-blance-max-tokens")), (200, Some("64000")), "{}", told.text);
    assert_eq!(shop.maker.last().json()["max_tokens"], 64_000);
    assert_eq!(told.header("x-blance-ignored"), Some("metadata"), "a hint that has no counterpart is named");
    body["seed"] = json!(7);
    let told = shop.ask(CHAT, &body).await;
    assert_eq!(
        (told.status, told.json()["error"]["param"].as_str()),
        (400, Some("seed")),
        "a wish is not dropped in silence"
    );
}

#[tokio::test]
async fn relay_5_2_a_request_is_never_converted_while_a_provider_of_its_own_format_is_there() {
    let shop = Shop::open().await;
    let gpt = MockModel::start().await;
    let (url, secret) = (gpt.url(), gpt.key().to_owned());
    let other = shop
        .world
        .db
        .provider_with("Maker Two", |new| {
            (new.wire, new.preset, new.base_url, new.secret) = ("openai", "openai".to_owned(), url, secret);
        })
        .await;
    shop.route(other.id, "gpt-x", 9).await;
    // Although the other route has the better priority.
    let told = shop.ask(CHAT, &chat("m-1", "halo")).await;
    assert_eq!((told.status, gpt.paid_calls(), shop.maker.paid_calls()), (200, 1, 0), "{}", told.text);
    assert_eq!(gpt.last().json()["model"], "gpt-x", "the provider's own name");
    assert_eq!(told.json()["choices"][0]["message"]["role"], "assistant");
    let told = shop.ask(MESSAGES, &message("m-1", "halo")).await;
    assert_eq!((told.status, shop.maker.paid_calls()), (200, 1));
    shop.world.is_clean().await;
}
