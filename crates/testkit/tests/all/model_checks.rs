use blance_testkit::recorded::{CLAUDE_CODE, CODEX_ADDITIONAL_TOOLS, CODEX_TOOLS, Recorded};
use blance_testkit::{Answer, ApiError, Endpoint, MockModel, OWNER_HEADERS, plain_client};
use serde_json::{Value, json};

/// Sends a body with the right key and version and returns the status and the answer.
pub async fn ask(model: &MockModel, path: &str, body: &Value) -> (u16, Value) {
    let answer = plain_client()
        .post(format!("{}{path}", model.url()))
        .bearer_auth(model.key())
        .header("anthropic-version", "2026-10-21")
        .json(body)
        .send()
        .await
        .unwrap();
    (answer.status().as_u16(), answer.json().await.unwrap())
}

pub fn message() -> Value {
    json!({"model": "claude-sonnet-5-6", "max_tokens": 100, "messages": [{"role": "user", "content": "Halo"}]})
}

fn count() -> Value {
    json!({"model": "claude-sonnet-5-6", "messages": [{"role": "user", "content": "Halo"}]})
}

pub fn chat() -> Value {
    json!({"model": "gpt-5.4-mini", "messages": [{"role": "user", "content": "Halo"}]})
}

pub fn response() -> Value {
    json!({"model": "gpt-6.2-sol", "input": "Halo"})
}

fn embedding() -> Value {
    json!({"model": "text-embedding-3-small", "input": "Halo"})
}

fn with(mut body: Value, field: &str, value: Value) -> Value {
    body[field] = value;
    body
}

fn without(mut body: Value, field: &str) -> Value {
    body.as_object_mut().unwrap().shift_remove(field);
    body
}

const MESSAGES: &str = "/v1/messages";
const COUNT: &str = "/v1/messages/count_tokens";
const CHAT: &str = "/v1/chat/completions";
const RESPONSES: &str = "/v1/responses";
const COUNT_INPUT: &str = "/v1/responses/input_tokens";
const EMBEDDINGS: &str = "/v1/embeddings";

#[tokio::test]
async fn every_endpoint_takes_a_plain_request() {
    let model = MockModel::start().await;
    for (path, body) in [
        (MESSAGES, message()),
        (COUNT, count()),
        (CHAT, chat()),
        (RESPONSES, response()),
        (COUNT_INPUT, response()),
        (EMBEDDINGS, embedding()),
    ] {
        let (status, answer) = ask(&model, path, &body).await;
        assert_eq!(status, 200, "{path}: {answer}");
    }
    assert!(model.refused().is_empty());
    assert_eq!((model.paid_calls(), model.seen().len()), (4, 6));
}

#[tokio::test]
async fn a_field_outside_the_official_list_is_refused() {
    let model = MockModel::start().await;
    let any = || json!("x");
    for (path, body, field) in [
        (MESSAGES, message(), "store"),
        (MESSAGES, message(), "max_completion_tokens"),
        (MESSAGES, message(), "context_management"),
        (MESSAGES, message(), "temperature"),
        (COUNT, count(), "metadata"),
        (COUNT, count(), "max_tokens"),
        (COUNT, count(), "stream"),
        (COUNT, count(), "service_tier"),
        (CHAT, chat(), "max_output_tokens"),
        (CHAT, chat(), "top_k"),
        (RESPONSES, response(), "max_completion_tokens"),
        (RESPONSES, response(), "messages"),
        (COUNT_INPUT, response(), "store"),
        (COUNT_INPUT, response(), "max_output_tokens"),
        (EMBEDDINGS, embedding(), "store"),
        (EMBEDDINGS, embedding(), "service_tier"),
        (EMBEDDINGS, embedding(), "safety_identifier"),
        (EMBEDDINGS, embedding(), "prompt_cache_key"),
        (EMBEDDINGS, embedding(), "max_tokens"),
        (EMBEDDINGS, embedding(), "stream_options"),
    ] {
        let (status, answer) = ask(&model, path, &with(body, field, any())).await;
        let text = answer["error"]["message"].as_str().unwrap();
        assert!(status == 400 && text.contains(field), "{path} {field}: {answer}");
        assert_eq!(answer["error"]["type"], "invalid_request_error");
        if path.starts_with("/v1/messages") {
            assert_eq!(text, format!("{field}: Extra inputs are not permitted"));
            assert!(answer["type"] == "error" && answer["request_id"].is_string());
        } else {
            assert_eq!(
                (&answer["error"]["param"], &answer["error"]["code"]),
                (&json!(field), &json!("unknown_parameter"))
            );
        }
    }
    assert_eq!(model.refused().len(), 20);
}

#[tokio::test]
async fn wrong_values_are_refused_as_the_real_services_do() {
    let model = MockModel::start().await;
    let stream = |body: Value| with(body, "stream", json!(true));
    let picture =
        json!([{"role": "user", "content": [{"type": "image", "source": {"type": "url", "url": "https://x"}}]}]);
    for (path, body, words) in [
        (MESSAGES, without(message(), "max_tokens"), "max_tokens: Field required"),
        (MESSAGES, with(message(), "max_tokens", json!(null)), "valid integer"),
        (MESSAGES, with(message(), "max_tokens", json!(1.5)), "valid integer"),
        (MESSAGES, with(message(), "max_tokens", json!(-1)), "valid integer"),
        (MESSAGES, with(message(), "stream", json!("true")), "stream:"),
        (MESSAGES, stream(with(message(), "max_tokens", json!(0))), "max_tokens: 0"),
        (MESSAGES, without(message(), "messages"), "messages: Field required"),
        (MESSAGES, with(message(), "messages", json!([])), "at least one message"),
        (MESSAGES, with(message(), "messages", json!([{"role": "tool", "content": "x"}])), "messages.0.role"),
        (MESSAGES, with(message(), "metadata", json!({"user_id": "x".repeat(513)})), "at most 512"),
        (MESSAGES, with(message(), "metadata", json!({"email": "x"})), "metadata.email"),
        (MESSAGES, without(message(), "model"), "model: Field required"),
        (COUNT, with(count(), "messages", picture), "`url` sources"),
        (CHAT, with(chat(), "max_tokens", json!(5)), "Use 'max_completion_tokens' instead"),
        (CHAT, with(chat(), "n", json!(1)), "Unsupported parameter: 'n'"),
        (CHAT, with(chat(), "stream_options", json!({"include_usage": true})), "only allowed when 'stream'"),
        (CHAT, with(stream(chat()), "stream_options", json!({"usage": true})), "stream_options.usage"),
        (CHAT, with(chat(), "messages", json!([{"role": "robot", "content": "x"}])), "messages[0].role"),
        (CHAT, with(chat(), "max_completion_tokens", json!("5")), "expected an integer"),
        (
            RESPONSES,
            with(stream(response()), "stream_options", json!({"include_usage": true})),
            "stream_options.include_usage",
        ),
        (RESPONSES, with(response(), "max_output_tokens", json!(15)), ">= 16"),
        (RESPONSES, with(response(), "tools", json!([{"name": "x"}])), "tools[0].type"),
        (RESPONSES, without(response(), "input"), "'input'"),
        (EMBEDDINGS, without(embedding(), "input"), "'input'"),
        (EMBEDDINGS, with(embedding(), "input", json!("")), "'$.input' is invalid"),
        (EMBEDDINGS, with(embedding(), "encoding_format", json!("hex")), "encoding_format"),
    ] {
        let (status, answer) = ask(&model, path, &body).await;
        let text = answer["error"]["message"].as_str().unwrap();
        assert!(status == 400 && text.contains(words), "{path}: {text}");
    }
    for limit in [json!(null), json!(5)] {
        assert_eq!(ask(&model, CHAT, &with(chat(), "max_completion_tokens", limit)).await.0, 200);
    }
}

#[tokio::test]
async fn version_key_and_headers_are_checked() {
    let model = MockModel::builder().keys(&["one", "two"]).start().await;
    let send = async |headers: &[(&str, &str)], body: String| {
        let mut post = plain_client().post(format!("{}{MESSAGES}", model.url())).body(body);
        for (name, value) in headers {
            post = post.header(*name, *value);
        }
        let answer = post.send().await.unwrap();
        let retry = answer.headers().get("x-should-retry").is_some();
        (answer.status().as_u16(), answer.json::<Value>().await.unwrap()["error"].clone(), retry)
    };
    let (json_type, version) = (("content-type", "application/json"), ("anthropic-version", "2023-06-01"));
    let body = message().to_string();
    for key in [("x-api-key", "one"), ("authorization", "Bearer two")] {
        assert_eq!(send(&[json_type, version, key], body.clone()).await.0, 200);
    }
    let key = ("x-api-key", "one");
    for (headers, status, words) in [
        (vec![json_type, key], 400, "anthropic-version: header is required"),
        (vec![json_type, key, ("anthropic-version", "2026-01-01")], 400, "not a valid version"),
        (vec![json_type, version], 401, "x-api-key header is required"),
        (vec![json_type, version, ("x-api-key", "three")], 401, "invalid x-api-key"),
        (vec![json_type, version, key, ("authorization", "Bearer two")], 401, "invalid x-api-key"),
        (vec![json_type, version, key, ("origin", "https://x")], 401, "CORS requests are not allowed"),
        (vec![version, key], 400, "content-type"),
        (vec![json_type, version, key, ("content-encoding", "gzip")], 400, "content-encoding"),
    ] {
        let (got, error, no_retry) = send(&headers, body.clone()).await;
        assert!(got == status && error["message"].as_str().unwrap().contains(words), "{got} {error}");
        assert_eq!(no_retry, status == 401, "{error}");
    }
    for bad in ["{", "[]", "{} {}", r#"{"model":"a","\u006dodel":"b"}"#] {
        assert_eq!(send(&[json_type, version, key], bad.to_owned()).await.0, 400, "{bad}");
    }
    // The old version still has the settings that the new one lost.
    let old = with(message(), "temperature", json!(1));
    assert_eq!(send(&[json_type, version, key], old.to_string()).await.0, 200);

    let list = |key: &'static str| plain_client().get(format!("{}/v1/models", model.url())).bearer_auth(key).send();
    model.set_keys(&["two"]);
    for (key, status) in [("one", 401), ("two", 200)] {
        assert_eq!(list(key).await.unwrap().status(), status);
    }
    let chat_with = |name: &'static str, value: &'static str| {
        plain_client()
            .post(format!("{}{CHAT}", model.url()))
            .bearer_auth("two")
            .header(name, value)
            .json(&chat())
            .send()
    };
    assert_eq!(chat_with("openai-organization", "org-customer").await.unwrap().status(), 401);
    assert_eq!(chat_with("openai-project", OWNER_HEADERS[7].1).await.unwrap().status(), 200);
}

#[tokio::test]
async fn other_makers_refuse_what_only_openai_has() {
    let model = MockModel::builder().other_maker().start().await;
    let stream = with(with(chat(), "max_tokens", json!(50)), "stream", json!(true));
    let options = |value: Value| with(stream.clone(), "stream_options", value);
    let answer = plain_client()
        .post(format!("{}{CHAT}", model.url()))
        .bearer_auth(model.key())
        .json(&options(json!({"include_usage": true})));
    assert_eq!(answer.send().await.unwrap().status(), 200);
    for field in ["max_completion_tokens", "store", "service_tier", "safety_identifier", "prompt_cache_key"] {
        assert_eq!(ask(&model, CHAT, &with(chat(), field, json!(1))).await.0, 400, "{field}");
    }
    let hidden = options(json!({"include_usage": true, "include_obfuscation": false}));
    assert_eq!(ask(&model, CHAT, &hidden).await.0, 400);
}

#[tokio::test]
async fn unknown_paths_methods_and_models_are_refused() {
    let model = MockModel::builder().only_models(&["claude-sonnet-5-6"]).start().await;
    let (status, answer) = ask(&model, "/v1/messages/batches", &message()).await;
    assert_eq!((status, &answer["error"]["type"]), (404, &json!("not_found_error")));
    let (status, answer) = ask(&model, CHAT, &chat()).await;
    assert_eq!((status, &answer["error"]["code"]), (404, &json!("model_not_found")));
    assert_eq!(ask(&model, MESSAGES, &message()).await.0, 200);
    let wrong = plain_client().get(format!("{}{MESSAGES}", model.url())).bearer_auth(model.key()).send();
    assert_eq!(wrong.await.unwrap().status(), 405);
    assert_eq!(plain_client().get(format!("{}/v1/batches", model.url())).send().await.unwrap().status(), 404);
}

#[tokio::test]
async fn recorded_requests_of_claude_code_and_codex_pass() {
    let model = MockModel::start().await;
    for text in [CLAUDE_CODE, CODEX_TOOLS, CODEX_ADDITIONAL_TOOLS] {
        let recorded = Recorded::read(text);
        let mut post = plain_client().post(format!("{}{}", model.url(), recorded.path)).bearer_auth(model.key());
        for (name, value) in recorded.own_headers() {
            post = post.header(name, value);
        }
        let answer = post.body(recorded.body.to_string()).send().await.unwrap();
        assert_eq!(answer.status(), 200, "{:?}", model.refused());
        let end = if text == CLAUDE_CODE { "event: message_stop" } else { "event: response.completed" };
        assert!(answer.text().await.unwrap().contains(end));
        assert_eq!(model.last().json(), recorded.body);
    }
}

#[tokio::test]
async fn the_script_decides_in_the_documented_order() {
    let model = MockModel::start().await;
    let said = async |path: &str, body: Value| {
        let (status, answer) = ask(&model, path, &body).await;
        (status, answer["content"][0]["text"].as_str().unwrap_or_default().to_owned())
    };
    model.always(Answer::text("otherwise"));
    model.when(|ask| ask.body["messages"][0]["content"].as_str()?.contains("rule").then(|| Answer::text("rule")));
    model.when(|ask| (ask.limit() == Some(7)).then(|| Answer::text("seven")));
    model.next_for(Endpoint::CountTokens, Answer::count(14));
    model.next(Answer::text("first"));
    model.next(Answer::error(ApiError::overloaded()));
    assert_eq!(ask(&model, COUNT, &count()).await.1, json!({"input_tokens": 14}));
    assert_eq!(ask(&model, COUNT, &count()).await.1, json!({"input_tokens": 25}));
    // A refused request does not use up an answer.
    assert_eq!(said(MESSAGES, without(message(), "max_tokens")).await.0, 400);
    let rule = || with(message(), "messages", json!([{"role": "user", "content": "the rule"}]));
    assert_eq!(said(MESSAGES, rule()).await.1, "first");
    assert_eq!(said(MESSAGES, rule()).await.0, 529);
    assert_eq!(said(MESSAGES, rule()).await.1, "rule");
    assert_eq!(said(MESSAGES, with(rule(), "max_tokens", json!(7))).await.1, "seven");
    assert_eq!(said(MESSAGES, message()).await.1, "otherwise");
    model.reset();
    assert_eq!(said(MESSAGES, rule()).await.1, "Hello from the mock model.");
}

#[tokio::test]
async fn what_a_gateway_must_never_send_is_refused() {
    let model = MockModel::start().await;
    let search = json!({"type": "web_search_20260318", "name": "web_search"});
    let added = json!([{"role": "user", "content": [
        {"type": "tool_addition", "tool": {"definition": {"type": "code_execution_20260521", "name": "x"}}},
    ]}]);
    let bare = json!([{"type": "reasoning", "id": "rs_1", "summary": [], "encrypted_content": null}]);
    for (path, body, wanted) in [
        // A server tool, also one that is added in the middle of a conversation.
        (MESSAGES, with(message(), "tools", json!([search])), 400),
        (MESSAGES, with(message(), "messages", added), 400),
        // An item that is only named stands for something stored in the owner's account.
        (RESPONSES, with(response(), "input", json!([{"role": "user", "content": "Halo"}, {"id": "msg_1"}])), 404),
        (RESPONSES, with(response(), "input", bare), 404),
        (COUNT_INPUT, with(response(), "input", json!([{"id": "rs_1"}])), 404),
    ] {
        let (status, answer) = ask(&model, path, &body).await;
        assert_eq!(status, wanted, "{path}: {answer}");
        assert!(status == 400 || answer["error"]["param"] == "input", "{answer}");
    }
    assert_eq!(model.refused().len(), 5);
    let own = json!([{"role": "user", "content": [
        {"type": "tool_addition", "tool": {"definition": {"name": "x", "input_schema": {"type": "object"}}}},
    ]}]);
    assert_eq!(ask(&model, MESSAGES, &with(message(), "messages", own)).await.0, 200, "the customer's own tool");
}
