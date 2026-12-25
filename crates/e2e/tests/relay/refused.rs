//! What cannot be priced, bounded or kept apart is refused with its name, before anything is sent or held (E13).

use blance_e2e::{chat, messages, responses, with};
use serde_json::{Value, json};

use crate::{CHAT, COUNT, MESSAGES, RESPONSES, Shop, gpt};

fn turn(part: &Value) -> Value {
    json!([{"role": "user", "content": [part]}])
}

/// Path, body, and the place that the refusal has to name.
fn refused() -> Vec<(&'static str, Value, String)> {
    let mut list = Vec::new();
    for (field, value) in [
        ("speed", json!("fast")),
        ("inference_geo", json!("eu")),
        ("mcp_servers", json!([{"type": "url", "url": "https://x.example", "name": "x"}])),
        ("container", json!("container_01AbCdEfGhIjKlMnOpQr")),
        ("fallbacks", json!([{"model": "m-2"}])),
        ("max_tokens", json!("100")),
        ("max_tokens", json!(-1)),
        ("max_tokens", json!(64_001)),
        ("stream", json!("yes")),
        ("Model", json!("m-2")),
        ("fallback_credit_token", json!("x")),
        ("compaction", json!({"trigger": 1})),
        ("thread", json!("thread_1")),
        ("resumption", json!({"id": "x"})),
        ("billing_policy", json!("x")),
    ] {
        list.push((MESSAGES, with(messages("x"), field, value), field.to_owned()));
    }
    for kind in
        ["web_search_20260318", "web_fetch_20260318", "code_execution_20260521", "advisor_20260301", "mcp_toolset"]
    {
        let tools = json!([{"name": "a", "input_schema": {}}, {"type": kind, "name": "x"}]);
        list.push((MESSAGES, with(messages("x"), "tools", tools), "tools[1]".to_owned()));
    }
    let first = "messages[0].content[0]";
    for source in [
        json!({"type": "document", "source": {"type": "url", "url": "https://x.example/a.pdf"}}),
        json!({"type": "image", "source": {"type": "file", "file_id": "file_01"}}),
        json!({"type": "container_upload", "file_id": "file_01"}),
        json!({"type": "thinking", "thinking": "", "signature": "bl1.abc"}),
    ] {
        for path in [MESSAGES, COUNT] {
            list.push((path, with(messages("x"), "messages", turn(&source)), first.to_owned()));
        }
    }
    for (field, value) in [
        ("n", json!(2)),
        ("service_tier", json!("flex")),
        ("web_search_options", json!({})),
        ("audio", json!({"voice": "x", "format": "wav"})),
        ("modalities", json!(["text", "audio"])),
        ("something_new", json!(1)),
        ("max_completion_tokens", json!(64_001)),
        ("prediction", json!({"type": "content", "content": "x"})),
        ("moderation", json!("auto")),
        ("functions", json!([{"name": "a", "parameters": {}}])),
        ("function_call", json!("auto")),
        ("stream_options", json!({"something_new": true})),
    ] {
        list.push((CHAT, with(gpt(chat("x")), field, value), field.to_owned()));
    }
    for (field, value) in [
        ("store", json!(true)),
        ("background", json!(true)),
        ("previous_response_id", json!("resp_1")),
        ("conversation", json!("conv_1")),
        ("prompt", json!({"id": "pmpt_1"})),
        ("something_new", json!(1)),
        ("context_management", json!([{"type": "compaction"}])),
        ("service_tier", json!("priority")),
        ("stream_options", json!({"include_usage": true})),
        ("reasoning", json!({"something_new": 1})),
    ] {
        list.push((RESPONSES, with(gpt(responses("x")), field, value), field.to_owned()));
    }
    for kind in ["web_search", "file_search", "code_interpreter", "image_generation", "mcp", "computer_use", "shell"] {
        let tools = json!([{"type": "function", "name": "a", "parameters": {}}, {"type": kind}]);
        list.push((RESPONSES, with(gpt(responses("x")), "tools", tools), "tools[1]".to_owned()));
    }
    for item in [
        json!({"id": "msg_1"}),
        json!({"type": "item_reference", "id": "rs_1"}),
        json!({"type": "web_search_call", "id": "ws_1"}),
        json!({"type": "message", "role": "user", "content": [{"type": "input_file", "file_url": "https://x"}]}),
        json!({"type": "message", "role": "user", "content": [{"type": "input_image", "file_id": "file-1"}]}),
    ] {
        list.push((RESPONSES, with(gpt(responses("x")), "input", json!([item])), "input[0]".to_owned()));
    }
    for part in [
        json!({"type": "file", "file": {"file_id": "file-1"}}),
        json!({"type": "input_audio", "input_audio": {"data": "", "format": "wav"}}),
        json!({"type": "image_url", "image_url": {"url": "file:///etc/passwd"}}),
    ] {
        list.push((CHAT, with(gpt(chat("x")), "messages", turn(&part)), first.to_owned()));
    }
    // The free counter refuses the same: a customer must not learn a price for what nobody can buy.
    for (field, value) in [("container", json!("c")), ("thread", json!("t")), ("fallbacks", json!([{"model": "m-2"}]))]
    {
        list.push((COUNT, with(messages("x"), field, value), field.to_owned()));
    }
    let input = json!({"model": "gpt-1", "input": "x"});
    list.push(("/v1/embeddings", with(input, "something_new", json!(1)), "something_new".to_owned()));
    list
}

#[tokio::test]
async fn e13_every_refused_field_tool_and_source_is_named_and_the_provider_sees_nothing() {
    let shop = Shop::open().await;
    let list = refused();
    assert!(list.len() > 60);
    for (path, body, place) in list {
        let told = shop.ask(path, &body).await;
        let (status, code) = told.refusal();
        assert_eq!(status, 400, "{path} {body}: {}", told.text);
        assert!(["invalid_request", "feature_not_offered"].contains(&code.as_str()), "{}", told.text);
        assert_eq!(told.json()["error"]["type"], "invalid_request_error");
        assert_eq!((told.header("x-should-retry"), told.header("retry-after")), (Some("false"), None));
        let answer = told.json();
        let param = answer.pointer("/error/param").or(answer.pointer("/error/details/param"));
        let param = param.and_then(Value::as_str).unwrap_or_default();
        assert!(param.starts_with(&place), "{path} {body}: {param:?} should name {place}: {}", told.message());
    }
    for broken in ["", "{\"model\":", "[]", "{}", r#"{"model":"small-1","model":"x","max_tokens":1,"messages":[]}"#] {
        let told = shop.caller.send(MESSAGES, broken).send().await.unwrap();
        assert_eq!(told.status(), 400, "{broken}");
    }
    assert_eq!(shop.maker().seen().iter().filter(|call| call.path.starts_with("/v1/")).count(), 0);
    assert_eq!(shop.db.one::<i64>("SELECT count(*) FROM requests").await, 0);
    assert_eq!(shop.db.one::<i64>("SELECT count(*) FROM wallets WHERE held <> 0").await, 0);
    shop.is_clean().await;
}
