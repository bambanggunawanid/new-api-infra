use blance_money::Usage;
use blance_testkit::{
    Answer, ApiError, Block, Iteration, MockModel, OWNER_HEADERS, Stop, ThinkingBlock, assert_json_includes,
    plain_client,
};
use serde_json::{Value, json};

use crate::model_checks::{ask, chat, message, response};

const USAGE: Usage = Usage { input: 1_000, write_5m: 300, write_1h: 40, read: 5_000, output: 260, thinking: 200 };

/// Sends a body and returns the text of the stream.
pub async fn stream(model: &MockModel, path: &str, body: &Value, beta: &str) -> String {
    let mut body = body.clone();
    body["stream"] = true.into();
    let mut post = plain_client().post(format!("{}{path}", model.url())).bearer_auth(model.key()).json(&body);
    if path == "/v1/messages" {
        post = post.header("anthropic-version", "2023-06-01");
    }
    if !beta.is_empty() {
        post = post.header("anthropic-beta", beta);
    }
    let answer = post.send().await.unwrap();
    assert_eq!(answer.headers()["content-type"], "text/event-stream; charset=utf-8");
    answer.text().await.unwrap()
}

/// The JSON of every event, and that names and blank lines are where they belong.
pub fn events(text: &str) -> Vec<Value> {
    let read = |frame: &str| {
        let data = frame.lines().last().unwrap().strip_prefix("data: ").unwrap();
        let data: Value = if data == "[DONE]" { "DONE".into() } else { serde_json::from_str(data).unwrap() };
        if let Some(name) = frame.strip_prefix("event: ") {
            assert_eq!(name.lines().next(), data["type"].as_str());
        }
        data
    };
    assert!(text.ends_with("\n\n"));
    text.trim_end().split("\n\n").map(read).collect()
}

fn joined(events: &[Value], path: &str) -> String {
    events.iter().filter_map(|event| event.pointer(path)?.as_str()).collect()
}

const ESTIMATES: &str = "effort-2025-11-24,thinking-token-count-2026-05-13";

#[tokio::test]
async fn messages_in_one_piece_and_as_a_stream_say_the_same() {
    let model = MockModel::start().await;
    model.always(
        Answer::text("Halo dunia, é\u{1f642}.").and_tool("cuaca", r#"{"kota":"Jakarta","hari":[1,2]}"#).think(130),
    );
    let (_, whole) = ask(&model, "/v1/messages", &message()).await;
    assert_json_includes(
        &whole,
        &json!({
            "type": "message", "role": "assistant", "model": "claude-sonnet-5-6", "stop_reason": "max_tokens",
            "usage": {"input_tokens": 25, "output_tokens": 100, "output_tokens_details": {"thinking_tokens": 100}},
        }),
    );
    let mut roomy = message();
    roomy["max_tokens"] = 1_000.into();
    let (_, whole) = ask(&model, "/v1/messages", &roomy).await;
    // 130 of thinking, 3 words, 4 pieces of the tool's input.
    assert_eq!((&whole["usage"]["output_tokens"], &whole["stop_reason"]), (&json!(137), &json!("tool_use")));
    let kinds: Vec<&str> = whole["content"].as_array().unwrap().iter().filter_map(|b| b["type"].as_str()).collect();
    assert_eq!(kinds, ["thinking", "text", "tool_use"]);
    assert_eq!(
        (&whole["content"][0]["thinking"], &whole["content"][1]["text"]),
        (&json!(""), &json!("Halo dunia, é\u{1f642}."))
    );
    assert_eq!(whole["content"][2]["input"], json!({"kota": "Jakarta", "hari": [1, 2]}));

    let all = events(&stream(&model, "/v1/messages", &roomy, ESTIMATES).await);
    assert_eq!(joined(&all, "/delta/text"), "Halo dunia, é\u{1f642}.");
    assert_eq!(joined(&all, "/delta/partial_json"), r#"{"kota":"Jakarta","hari":[1,2]}"#);
    let estimates: Vec<u64> = all.iter().filter_map(|e| e["delta"]["estimated_tokens"].as_u64()).collect();
    assert_eq!(estimates, [50, 50, 30]);
    assert_eq!(joined(&all, "/delta/signature").len(), 780);
    assert_eq!(all[0]["message"]["usage"]["input_tokens"], 25);
    assert_eq!(all[0]["message"]["usage"]["output_tokens"], 1);
    assert_eq!(all.iter().filter(|e| e["type"] == "ping").count(), 1);
    let last = &all[all.len() - 2];
    assert_eq!((&last["usage"]["output_tokens"], &last["delta"]["stop_reason"]), (&json!(137), &json!("tool_use")));
    assert_eq!(all[all.len() - 1], json!({"type": "message_stop"}));

    // Without the beta value nobody hears how much was thought.
    let quiet = events(&stream(&model, "/v1/messages", &roomy, "").await);
    assert!(quiet.iter().all(|e| e["delta"].get("estimated_tokens").is_none()));
    // Thinking is shown when it is asked for.
    roomy["thinking"] = json!({"type": "adaptive", "display": "summarized"});
    let shown = events(&stream(&model, "/v1/messages", &roomy, ESTIMATES).await);
    assert_eq!(joined(&shown, "/delta/thinking"), "Let me see.");
}

#[tokio::test]
async fn the_numbers_are_exactly_the_ordered_ones_in_every_format() {
    let model = MockModel::start().await;
    let steps = vec![Iteration { kind: "compaction".to_owned(), model: Some("x".to_owned()), usage: USAGE }];
    model.always(Answer::text("ok").usage(USAGE).iterations(steps));
    let mut body = message();
    body["max_tokens"] = 500.into();
    let (_, whole) = ask(&model, "/v1/messages", &body).await;
    let usage = json!({
        "input_tokens": 1_000, "cache_creation_input_tokens": 340, "cache_read_input_tokens": 5_000,
        "cache_creation": {"ephemeral_5m_input_tokens": 300, "ephemeral_1h_input_tokens": 40},
        "output_tokens": 260, "output_tokens_details": {"thinking_tokens": 200},
        "iterations": [{"type": "compaction", "model": "x", "output_tokens": 260, "cache_read_input_tokens": 5_000}],
    });
    assert_json_includes(&whole["usage"], &usage);
    let all = events(&stream(&model, "/v1/messages", &body, "").await);
    assert_json_includes(&all[all.len() - 2]["usage"], &usage);

    let usage = json!({
        "prompt_tokens": 6_340, "completion_tokens": 260, "total_tokens": 6_600,
        "prompt_tokens_details": {"cached_tokens": 5_000, "cache_write_tokens": 340},
        "completion_tokens_details": {"reasoning_tokens": 200},
    });
    assert_json_includes(&ask(&model, "/v1/chat/completions", &chat()).await.1["usage"], &usage);
    let mut body = chat();
    body["stream_options"] = json!({"include_usage": true, "include_obfuscation": false});
    let all = events(&stream(&model, "/v1/chat/completions", &body, "").await);
    assert_eq!(all[all.len() - 2]["choices"], json!([]));
    assert_json_includes(&all[all.len() - 2]["usage"], &usage);
    assert!(all[..all.len() - 2].iter().all(|e| e["usage"].is_null() && e.get("obfuscation").is_none()));

    let usage = json!({
        "input_tokens": 6_340, "output_tokens": 260, "total_tokens": 6_600,
        "input_tokens_details": {"cached_tokens": 5_000, "cache_write_tokens": 340,
            "cache_write_tokens_details": {"ttl_30m_tokens": 300, "ttl_12h_tokens": 40}},
        "output_tokens_details": {"reasoning_tokens": 200},
    });
    assert_json_includes(&ask(&model, "/v1/responses", &response()).await.1["usage"], &usage);
    let all = events(&stream(&model, "/v1/responses", &response(), "").await);
    assert_json_includes(&all[all.len() - 1]["response"]["usage"], &usage);
    let (_, counted) = ask(&model, "/v1/responses/input_tokens", &response()).await;
    assert_eq!(counted, json!({"object": "response.input_tokens", "input_tokens": 25}));
    assert_eq!(Answer::text("ok").usage(USAGE).tokens(None), USAGE);
    let cut = Answer::text("ok").usage(USAGE).tokens(Some(100));
    assert_eq!(cut, Usage { output: 100, thinking: 100, ..USAGE });
}

#[tokio::test]
async fn chat_streams_and_wholes_agree_and_usage_comes_only_when_asked() {
    let model = MockModel::start().await;
    model.always(Answer::text("Halo dunia").and_tool("a", "{\"x\":1}").and_tool("b", "").think(20));
    let (_, whole) = ask(&model, "/v1/chat/completions", &chat()).await;
    let choice = &whole["choices"][0];
    assert_eq!((&choice["message"]["content"], &choice["finish_reason"]), (&json!("Halo dunia"), &json!("tool_calls")));
    let calls = choice["message"]["tool_calls"].as_array().unwrap();
    assert_eq!(
        (&calls[0]["function"]["arguments"], &calls[1]["function"]["arguments"]),
        (&json!("{\"x\":1}"), &json!(""))
    );

    let text = stream(&model, "/v1/chat/completions", &chat(), "").await;
    assert!(!text.contains("event:") && !text.contains("\"usage\""));
    let all = events(&text);
    assert_eq!(all[all.len() - 1], "DONE");
    assert_eq!(all[0]["choices"][0]["delta"]["role"], "assistant");
    assert!(all[0]["obfuscation"].is_string());
    assert_eq!(joined(&all, "/choices/0/delta/content"), "Halo dunia");
    assert_eq!(joined(&all, "/choices/0/delta/tool_calls/0/function/arguments"), "{\"x\":1}");
    let starts: Vec<&Value> =
        all.iter().filter_map(|e| e.pointer("/choices/0/delta/tool_calls/0")).filter(|c| c["id"].is_string()).collect();
    assert_eq!((&starts[0]["index"], &starts[1]["index"]), (&json!(0), &json!(1)));
    let id = |call: &Value| call["id"].as_str().unwrap().to_owned();
    assert!(id(starts[0]).starts_with("call_Mock") && id(starts[0]) != id(&calls[0]), "no two answers share an id");

    let other = MockModel::builder().other_maker().start().await;
    other.always(Answer::text("Halo").think(20));
    let all = events(&stream(&other, "/v1/chat/completions", &chat(), "").await);
    assert_eq!(joined(&all, "/choices/0/delta/reasoning_content"), "Let me see.");
}

#[tokio::test]
async fn responses_repeat_the_request_and_seal_reasoning_only_when_asked() {
    let model = MockModel::start().await;
    let thinking = ThinkingBlock { tokens: 40, text: String::new(), sealed_bytes: 900, estimates: false };
    model.always(Answer::text("Halo dunia").and_tool("cuaca", "{\"kota\":\"Jakarta\"}").think_as(thinking));
    let mut body = response();
    body["instructions"] = "Be brief.".into();
    body["tools"] = json!([{"type": "function", "name": "cuaca", "parameters": {"z": 1, "a": 2}}]);
    let plain = events(&stream(&model, "/v1/responses", &body, "").await);
    assert!(!plain.iter().any(|e| e.to_string().contains("encrypted_content")));
    body["include"] = json!(["reasoning.encrypted_content"]);
    let all = events(&stream(&model, "/v1/responses", &body, "").await);
    for (number, event) in all.iter().enumerate() {
        assert_eq!(event["sequence_number"], number);
    }
    let names: Vec<&str> = all.iter().filter_map(|e| e["type"].as_str()).collect();
    assert_eq!(
        names[..4],
        ["response.created", "response.in_progress", "response.output_item.added", "response.output_item.done"]
    );
    assert_eq!(all[3]["item"]["encrypted_content"].as_str().unwrap().len(), 900);
    assert_eq!(joined(&all[4..9], "/delta"), "Halo dunia");
    let end = &all[all.len() - 1]["response"];
    assert_eq!((&end["status"], &end["instructions"]), (&json!("completed"), &json!("Be brief.")));
    assert_eq!(end["tools"].to_string(), body["tools"].to_string(), "the order of keys stays");
    let kinds: Vec<&str> = end["output"].as_array().unwrap().iter().filter_map(|item| item["type"].as_str()).collect();
    assert_eq!(kinds, ["reasoning", "message", "function_call"]);
    assert_eq!(end["output"][2]["arguments"], "{\"kota\":\"Jakarta\"}");
    let (_, whole) = ask(&model, "/v1/responses", &body).await;
    // Every answer has ids of its own for its calls.
    let without = |output: &Value| {
        let mut output = output.clone();
        output[2]["call_id"] = Value::Null;
        output
    };
    assert_ne!(whole["output"][2]["call_id"], end["output"][2]["call_id"]);
    assert_eq!((without(&whole["output"]), &whole["usage"]), (without(&end["output"]), &end["usage"]));
}

/// Codex offers the newest models one tool in free text, in a namespace that comes with the input.
#[tokio::test]
async fn a_custom_tool_is_called_with_free_text() {
    let model = MockModel::start().await;
    model.always(Answer::tool("exec", "text(1 + 1)"));
    let tools = json!([{"type": "namespace", "name": "functions", "description": "Tools", "tools": [
        {"type": "custom", "name": "exec", "description": "Runs a script"}]}]);
    let body = json!({"model": "gpt-6.2-sol", "max_output_tokens": 500, "stream": true, "input": [
        {"type": "additional_tools", "role": "developer", "tools": tools}, {"role": "user", "content": "Add"}]});
    let all = events(&stream(&model, "/v1/responses", &body, "").await);
    let names: Vec<&str> = all.iter().filter_map(|e| e["type"].as_str()).collect();
    let (delta, done) = ("response.custom_tool_call_input.delta", "response.custom_tool_call_input.done");
    assert!(names.contains(&delta) && names.contains(&done), "{names:?}");
    let call = &all[all.len() - 1]["response"]["output"][0];
    let told = ["type", "namespace", "name", "input"].map(|field| call[field].as_str().unwrap_or_default());
    assert_eq!(told, ["custom_tool_call", "functions", "exec", "text(1 + 1)"]);
    assert_eq!(call["arguments"], Value::Null);
}

#[tokio::test]
async fn an_answer_ends_at_the_limit_of_the_request() {
    let model = MockModel::start().await;
    model.always(Answer::text("one two three four five").think(10));
    let mut body = message();
    body["max_tokens"] = 12.into();
    let (_, whole) = ask(&model, "/v1/messages", &body).await;
    assert_eq!((&whole["content"][1]["text"], &whole["stop_reason"]), (&json!("one two "), &json!("max_tokens")));
    assert_eq!(whole["usage"]["output_tokens"], 12);
    body["max_tokens"] = 4.into();
    let (_, whole) = ask(&model, "/v1/messages", &body).await;
    assert_eq!((whole["content"].as_array().unwrap().len(), &whole["usage"]["output_tokens"]), (1, &json!(4)));
    body["max_tokens"] = 0.into();
    let (_, whole) = ask(&model, "/v1/messages", &body).await;
    assert_eq!(
        (&whole["content"], &whole["stop_reason"], &whole["usage"]["output_tokens"]),
        (&json!([]), &json!("max_tokens"), &json!(0))
    );
    let mut body = response();
    body["max_output_tokens"] = 16.into();
    model.always(Answer::long(500));
    let (_, whole) = ask(&model, "/v1/responses", &body).await;
    assert_eq!(
        (&whole["status"], &whole["incomplete_details"]["reason"]),
        (&json!("incomplete"), &json!("max_output_tokens"))
    );
    model.always(Answer::long(500).ignoring_the_limit());
    assert_eq!(ask(&model, "/v1/responses", &body).await.1["usage"]["output_tokens"], 500);
    let mut body = chat();
    body["max_completion_tokens"] = 3.into();
    model.always(Answer::long(5));
    let (_, whole) = ask(&model, "/v1/chat/completions", &body).await;
    assert_eq!(
        (&whole["choices"][0]["finish_reason"], &whole["usage"]["completion_tokens"]),
        (&json!("length"), &json!(3))
    );
}

#[tokio::test]
async fn reasons_to_stop_missing_numbers_and_other_oddities() {
    let model = MockModel::start().await;
    for (stop, reason, chat_reason) in [
        (Stop::Refused("cyber".to_owned()), "refusal", "content_filter"),
        (Stop::Sequence("END".to_owned()), "stop_sequence", "stop"),
        (Stop::ContextFull, "model_context_window_exceeded", "length"),
        (Stop::Done, "end_turn", "stop"),
    ] {
        model.always(Answer::text("x").stop(stop));
        let (_, whole) = ask(&model, "/v1/messages", &message()).await;
        assert_eq!(whole["stop_reason"], reason);
        assert_eq!(whole["stop_details"]["category"] == "cyber", reason == "refusal");
        assert_eq!(whole["stop_sequence"] == "END", reason == "stop_sequence");
        assert_eq!(ask(&model, "/v1/chat/completions", &chat()).await.1["choices"][0]["finish_reason"], chat_reason);
    }
    model.always(Answer::text("x").without_usage());
    for (path, body) in [("/v1/messages", message()), ("/v1/chat/completions", chat()), ("/v1/responses", response())] {
        assert!(ask(&model, path, &body).await.1["usage"].is_null(), "{path}");
        assert!(!stream(&model, path, &body, "").await.contains("\"output_tokens\":"), "{path}");
    }
    model.always(Answer::text("x").without_final_usage().usage_at_start(USAGE));
    let all = events(&stream(&model, "/v1/messages", &message(), "").await);
    assert_eq!(all[0]["message"]["usage"]["cache_read_input_tokens"], 5_000);
    assert!(all[all.len() - 2].get("usage").is_none());
    model.always(Answer::text("x").iterations(Vec::new()).from_model("claude-other").pings(3));
    let all = events(&stream(&model, "/v1/messages", &message(), "").await);
    assert_eq!(
        (&all[all.len() - 2]["usage"]["iterations"], &all[0]["message"]["model"]),
        (&json!([]), &json!("claude-other"))
    );
    assert_eq!(all.iter().filter(|e| e["type"] == "ping").count(), 3);
    let own = Block::Tool { id: "toolu_mine".to_owned(), name: "t".to_owned(), input: "{}".to_owned() };
    model.always(Answer::empty().block(own));
    assert_eq!(ask(&model, "/v1/messages", &message()).await.1["content"][0]["id"], "toolu_mine");
}

#[tokio::test]
async fn embeddings_and_lists() {
    let model = MockModel::start().await;
    let body = |input: Value, more: Value| {
        let mut body = json!({"model": "text-embedding-3-small", "input": input});
        body.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        body
    };
    let one = ask(&model, "/v1/embeddings", &body(json!("Halo"), json!({"dimensions": 3}))).await.1;
    assert_eq!(one["data"][0]["embedding"], json!([1.0, 0.0, 0.0]));
    assert_eq!(one["usage"], json!({"prompt_tokens": 25, "total_tokens": 25}));
    let many =
        ask(&model, "/v1/embeddings", &body(json!(["a", "b"]), json!({"encoding_format": "base64", "dimensions": 2})))
            .await
            .1;
    assert_eq!(
        (&many["data"][0]["embedding"], &many["data"][1]["embedding"]),
        (&json!("AACAPwAAAAA="), &json!("AAAAAAAAgD8="))
    );
    let ids = ask(&model, "/v1/embeddings", &body(json!([1, 2, 3]), json!({}))).await.1;
    assert_eq!(ids["data"].as_array().unwrap().len(), 1);

    let get = async |path: &str, version: bool| {
        let mut get = plain_client().get(format!("{}{path}", model.url())).bearer_auth(model.key());
        if version {
            get = get.header("anthropic-version", "2023-06-01");
        }
        let answer = get.send().await.unwrap();
        (answer.status().as_u16(), answer.json::<Value>().await.unwrap())
    };
    let (_, list) = get("/v1/models", true).await;
    assert_eq!((&list["first_id"], &list["data"][0]["type"]), (&json!("claude-opus-5-6"), &json!("model")));
    let (_, list) = get("/v1/models", false).await;
    assert_eq!((&list["object"], &list["data"][0]["object"]), (&json!("list"), &json!("model")));
    assert_eq!(get("/v1/models/gpt-5.4-mini", false).await.1["id"], "gpt-5.4-mini");
    assert_eq!(get("/v1/models/none", true).await.0, 404);
}

#[tokio::test]
async fn errors_come_in_the_format_of_the_endpoint_with_their_headers() {
    let model = MockModel::start().await;
    let named = [
        ApiError::invalid("x"),
        ApiError::prompt_too_long(),
        ApiError::with_owner_ids(),
        ApiError::too_large(),
        ApiError::unprocessable(),
        ApiError::content_refused(),
        ApiError::other_organization(),
        ApiError::model_not_found("m"),
        ApiError::model_forbidden("m"),
        ApiError::bad_key(),
        ApiError::cors(),
        ApiError::key_forbidden(),
        ApiError::rate_limited(17),
        ApiError::slow_down(),
        ApiError::overloaded(),
        ApiError::server_overloaded(),
        ApiError::internal(),
        ApiError::timed_out(),
    ];
    for error in named.into_iter().chain(ApiError::account_list()) {
        for (path, body) in
            [("/v1/messages", message()), ("/v1/chat/completions", chat()), ("/v1/responses", response())]
        {
            model.next(Answer::error(error.clone()));
            let post = plain_client().post(format!("{}{path}", model.url())).bearer_auth(model.key());
            let answer = post.header("anthropic-version", "2023-06-01").json(&body).send().await.unwrap();
            assert_eq!(answer.status().as_u16(), error.status);
            for (name, value) in &error.headers {
                assert_eq!(answer.headers()[name.as_str()], value.as_str());
            }
            for (name, value) in OWNER_HEADERS {
                assert_eq!(answer.headers()[*name], *value);
            }
            let anthropic = path == "/v1/messages";
            assert!(answer.headers().contains_key(if anthropic { "request-id" } else { "x-request-id" }));
            let body: Value = answer.json().await.unwrap();
            let code = if anthropic { &body["error"]["details"]["error_code"] } else { &body["error"]["code"] };
            assert_eq!(code.as_str(), error.code.as_deref());
            assert_eq!(
                (&body["error"]["message"], &body["error"]["type"]),
                (&json!(error.message), &json!(error.kind))
            );
            assert_eq!(body["type"] == "error", anthropic);
        }
    }
    // The one that looks like an error of the request.
    let own = ApiError::own_spend_limit();
    assert!(own.status == 400 && own.code.is_none() && own.message.starts_with("You have reached your specified"));
    assert!(ApiError::tier_spend_limit().message.starts_with("You have reached your API usage limits"));
}
