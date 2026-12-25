//! What cannot be priced, bounded or kept apart is refused: a 400 that names it, nothing sent, nothing held (E13).

use serde_json::{Value, json};

use crate::world::{Shop, chat, message, responses};

fn with(mut body: Value, field: &str, value: Value) -> Value {
    body[field] = value;
    body
}

fn turn(part: &Value) -> Value {
    json!([{"role": "user", "content": [part]}])
}

const MESSAGES: &str = "/v1/messages";
const COUNT: &str = "/v1/messages/count_tokens";
const CHAT: &str = "/v1/chat/completions";
const RESPONSES: &str = "/v1/responses";

/// Path, body, and the place that the error has to name.
fn refused_by_anthropic() -> Vec<(&'static str, Value, &'static str)> {
    let mut list = Vec::new();
    for (field, value) in [
        ("speed", json!("fast")),
        ("inference_geo", json!("eu")),
        ("mcp_servers", json!([{"type": "url", "url": "https://x.example", "name": "x"}])),
        ("container", json!("container_01AbCdEfGhIjKlMnOpQr")),
        ("fallbacks", json!([{"model": "m-2"}])),
        ("something_new", json!({"id": "file_01AbCdEfGhIjKlMnOpQr"})),
        ("max_tokens", json!("100")),
        ("max_tokens", json!(1.5)),
        ("max_tokens", json!(-1)),
        ("max_tokens", json!(64_001)),
        ("stream", json!("yes")),
        ("Model", json!("m-2")),
    ] {
        list.push((MESSAGES, with(message("m-1", "x"), field, value), field));
    }
    for kind in
        ["web_search_20260318", "web_fetch_20260318", "code_execution_20260521", "advisor_20260301", "mcp_toolset"]
    {
        let tool = json!({"type": kind, "name": "x"});
        list.push((
            MESSAGES,
            with(message("m-1", "x"), "tools", json!([{"name": "a", "input_schema": {}}, tool])),
            "tools.1",
        ));
        let added = turn(&json!({"type": "tool_addition", "tool": {"definition": tool}}));
        list.push((MESSAGES, with(message("m-1", "x"), "messages", added), "messages.0.content.0.tool.definition"));
    }
    for (source, place) in [
        (
            json!({"type": "document", "source": {"type": "url", "url": "https://x.example/a.pdf"}}),
            "messages.0.content.0",
        ),
        (json!({"type": "image", "source": {"type": "file", "file_id": "file_01"}}), "messages.0.content.0"),
        (json!({"type": "container_upload", "file_id": "file_01"}), "messages.0.content.0"),
        (json!({"type": "thinking", "thinking": "", "signature": "bl1.abc"}), "messages.0.content.0"),
    ] {
        list.push((MESSAGES, with(message("m-1", "x"), "messages", turn(&source)), place));
        list.push((COUNT, with(message("m-1", "x"), "messages", turn(&source)), place));
    }
    list
}

fn refused_by_openai() -> Vec<(&'static str, Value, &'static str)> {
    let mut list = Vec::new();
    for (field, value) in [
        ("n", json!(2)),
        ("service_tier", json!("flex")),
        ("web_search_options", json!({})),
        ("audio", json!({"voice": "x", "format": "wav"})),
        ("modalities", json!(["text", "audio"])),
        ("something_new", json!(1)),
        ("max_completion_tokens", json!(1e3)),
        ("max_completion_tokens", json!("100")),
        ("max_completion_tokens", json!(64_001)),
    ] {
        list.push((CHAT, with(chat("m-1", "x"), field, value), field));
    }
    for (field, value) in [
        ("store", json!(true)),
        ("background", json!(true)),
        ("previous_response_id", json!("resp_1")),
        ("conversation", json!("conv_1")),
        ("prompt", json!({"id": "pmpt_1"})),
        ("context_management", json!([])),
        ("something_new", json!(1)),
        ("max_output_tokens", json!(64_001)),
    ] {
        list.push((RESPONSES, with(responses("m-1", "x"), field, value), field));
    }
    for (item, place) in [
        (json!({"id": "msg_1"}), "input[0]"),
        (json!({"type": "item_reference", "id": "rs_1"}), "input[0].type"),
        // What the SDKs give back when nobody asked for the sealed text: only a name for something that is not stored.
        (json!({"type": "reasoning", "id": "rs_1", "summary": [], "encrypted_content": null}), "input[0]"),
        (json!({"type": "web_search_call", "id": "ws_1"}), "input[0].type"),
        (
            json!({"type": "message", "role": "user", "content": [{"type": "input_image", "file_id": "file-1"}]}),
            "input[0]",
        ),
        (
            json!({"type": "message", "role": "user", "content": [{"type": "input_file", "file_url": "https://x"}]}),
            "input[0]",
        ),
        (
            json!({"type": "message", "role": "user", "content": [{"type": "input_audio", "input_audio": {}}]}),
            "input[0]",
        ),
        (json!({"type": "additional_tools", "tools": [{"type": "web_search"}]}), "input[0].tools[0].type"),
        (json!({"type": "tool_search_output", "tools": [{"type": "mcp"}]}), "input[0].tools[0].type"),
    ] {
        list.push((RESPONSES, with(responses("m-1", "x"), "input", json!([item])), place));
    }
    for kind in [
        "web_search",
        "file_search",
        "code_interpreter",
        "image_generation",
        "mcp",
        "computer_use",
        "shell",
        "tool_search",
    ] {
        let tools = json!([{"type": "function", "name": "a", "parameters": {}}, {"type": kind}]);
        list.push((RESPONSES, with(responses("m-1", "x"), "tools", tools), "tools[1]"));
        let inside = json!([{"type": "namespace", "name": "n", "tools": [{"type": kind}]}]);
        list.push((RESPONSES, with(responses("m-1", "x"), "tools", inside), "tools[0].tools[0]"));
    }
    for part in [
        json!({"type": "file", "file": {"file_id": "file-1"}}),
        json!({"type": "input_audio", "input_audio": {"data": "", "format": "wav"}}),
        json!({"type": "video_url", "video_url": {"url": "https://x"}}),
        json!({"type": "image_url", "image_url": {"url": "file:///etc/passwd"}}),
    ] {
        list.push((CHAT, with(chat("m-1", "x"), "messages", turn(&part)), "messages[0].content[0]"));
    }
    list
}

#[tokio::test]
async fn e13_every_refusal_names_the_place_and_nothing_was_sent_or_held() {
    for (shop, list) in [(Shop::open().await, refused_by_anthropic()), (Shop::openai().await, refused_by_openai())] {
        assert!(list.len() > 25);
        for (path, body, place) in list {
            let told = shop.ask(path, &body).await;
            assert_eq!(told.status, 400, "{path} {body}: {}", told.text);
            assert!(["invalid_request", "feature_not_offered"].contains(&told.code().as_str()), "{}", told.text);
            assert_eq!(told.json()["error"]["type"], "invalid_request_error");
            assert_eq!((told.header("x-should-retry"), told.header("retry-after")), (Some("false"), None));
            let answer = told.json();
            let param = answer.pointer("/error/param").or(answer.pointer("/error/details/param"));
            let param = param.and_then(Value::as_str).unwrap_or_default().to_owned();
            let wanted = place.replace("tools.1", "tools[1]").replace("messages.0.content.0", "messages[0].content[0]");
            let (spelled, dotted) = (param.starts_with(&wanted), told.message().starts_with(place));
            assert!(spelled || dotted, "{path} {body}: {param} should name {place}: {}", told.message());
            if path == MESSAGES && !["Model", "max_tokens"].contains(&place) {
                assert!(dotted, "coding tools look for the place at the front: {}", told.message());
            }
        }
        assert_eq!(shop.maker.seen().len(), 0, "the provider saw nothing");
        assert_eq!(shop.world.db.one::<i64>("SELECT count(*) FROM requests").await, 0);
        shop.world.is_clean().await;
    }
}

#[tokio::test]
async fn relay_5_4_a_pdf_that_nobody_can_count_is_refused_and_the_answer_names_the_way_that_works() {
    let (claude, gpt) = (Shop::open().await, Shop::openai().await);
    let source = json!({"type": "base64", "media_type": "application/pdf", "data": "JVBERi0xLjQK"});
    let pdf = json!({"type": "document", "source": source});
    let picture = json!({"type": "image", "source": {"type": "url", "url": "https://x.example/a.png"}});
    let file = json!({"type": "file", "file": {"file_data": "data:application/pdf;base64,JVBERi0xLjQK"}});
    let of = |mut body: Value, parts: Value| {
        body["messages"][0]["content"] = parts;
        body
    };
    let refused = async |shop: &Shop, path: &str, body: Value, words: &[&str]| {
        let told = shop.ask(path, &body).await;
        assert_eq!((told.status, told.code().as_str()), (400, "feature_not_offered"), "{}", told.text);
        for word in words {
            assert!(told.message().contains(word), "{word}: {}", told.message());
        }
        assert_eq!(shop.maker.seen().len(), 0);
        assert_eq!(shop.world.db.one::<i64>("SELECT count(*) FROM requests").await, 0);
    };
    let ways = ["/v1/responses", "/v1/messages"];
    refused(&gpt, CHAT, of(chat("m-1", "x"), json!([file])), &ways).await;
    let both = of(message("m-1", "x"), json!([pdf, picture]));
    refused(&claude, MESSAGES, both, &["pictures that are sent inline"]).await;
    claude.world.db.sql(r#"UPDATE providers SET options = '{"counter": false}'"#).await;
    let alone = of(message("m-1", "x"), json!([pdf]));
    refused(&claude, MESSAGES, alone, &["PDF files are not offered for this model."]).await;
}

// PAR-263
#[tokio::test]
async fn e13_broken_bodies_get_a_sentence_and_no_provider_is_asked() {
    let shop = Shop::open().await;
    let deep = format!(r#"{{"model":"m-1","max_tokens":1,"messages":{}{}}}"#, "[".repeat(200), "]".repeat(200));
    let long = format!(r#"{{"model":"{}","max_tokens":1,"messages":[]}}"#, "m".repeat(101));
    for (body, sentence) in [
        ("", "not valid JSON"),
        ("{\"model\":", "not valid JSON"),
        ("[]", "must be a JSON object"),
        ("{}", "model: Field required"),
        (r#"{"model":"m-1","messages":[]}"#, "max_tokens: Field required"),
        (r#"{"model":"m-1","model":"m-2","max_tokens":1,"messages":[]}"#, "twice"),
        (r#"{"model":"m-1","m\u006fdel":"m-2","max_tokens":1,"messages":[]}"#, "twice"),
        ("{\"model\":\"m-1\",\"max_tokens\":1,\"messages\":[\"\u{0}\"]}", "not valid JSON"),
        (deep.as_str(), "128 levels"),
        (long.as_str(), "100 characters"),
    ] {
        let url = shop.world.url("/v1/messages");
        let request = shop.world.http.post(url).header("x-api-key", shop.key.secret.expose()).body(body.to_owned());
        let told = crate::world::Told::read(request.send().await.unwrap()).await;
        assert_eq!(told.status, 400, "{body}");
        assert!(told.message().contains(sentence), "{body}: {}", told.message());
    }
    assert_eq!(shop.maker.seen().len(), 0);
}

// PAR-251, PAR-256, PAR-260, PAR-261, PAR-262, PAR-263
#[tokio::test]
async fn relay_5_8_every_refusal_has_the_status_type_and_retry_words_of_its_row() {
    let shop = Shop::openai().await;
    let db = &shop.world.db;
    db.sql("UPDATE api_keys SET models = '[\"m-9\"]'").await;
    let (path, body) = ("/v1/chat/completions", chat("m-1", "x"));
    let claude = message("m-1", "x");
    // The key does not open this model.
    let told = shop.ask(path, &body).await;
    let error = |told: &crate::world::Told| {
        let error = told.json()["error"].clone();
        let hint = (told.header("x-should-retry").map(str::to_owned), told.header("retry-after").map(str::to_owned));
        (told.status, told.code(), error["type"].as_str().unwrap().to_owned(), hint.0, hint.1)
    };
    let wanted = |status: u16, code: &str, kind: &str, retry: Option<&str>, after: Option<&str>| {
        let text = |text: Option<&str>| text.map(str::to_owned);
        (status, code.to_owned(), kind.to_owned(), text(retry), text(after))
    };
    let no = Some("false");
    assert_eq!(error(&told), wanted(403, "model_not_allowed", "invalid_request_error", no, None));
    let told = shop.ask("/v1/messages", &claude).await;
    assert_eq!(error(&told), wanted(403, "model_not_allowed", "permission_error", no, Some("3600")));
    db.sql("UPDATE api_keys SET models = NULL").await;

    for (sql, status, code, openai, anthropic) in [
        ("state = 'paused'", 403, "key_paused", "invalid_request_error", "permission_error"),
        ("state = 'blocked'", 403, "key_blocked", "invalid_request_error", "permission_error"),
        ("state = 'active', expires_at = 5", 401, "key_expired", "invalid_request_error", "authentication_error"),
        (
            "expires_at = NULL, ip_nets = '[\"198.51.100.0/24\"]'",
            403,
            "ip_not_allowed",
            "invalid_request_error",
            "permission_error",
        ),
    ] {
        db.sql(format!("UPDATE api_keys SET {sql}")).await;
        assert_eq!(error(&shop.ask(path, &body).await), wanted(status, code, openai, no, None));
        assert_eq!(error(&shop.ask("/v1/messages", &claude).await), wanted(status, code, anthropic, no, Some("3600")));
    }
    let from = async |header: &str| {
        let request = shop.post(path, &body).header(header, "198.51.100.9");
        request.send().await.unwrap().status().as_u16()
    };
    // The address is what our own edge says. A client can write whatever it likes into the other header.
    assert_eq!((from("x-real-ip").await, from("x-forwarded-for").await), (200, 403));
    db.sql("UPDATE api_keys SET ip_nets = NULL").await;
    db.sql("UPDATE users SET state = 'frozen'").await;
    assert_eq!(error(&shop.ask(path, &body).await), wanted(403, "account_on_hold", "invalid_request_error", no, None));
    db.sql("UPDATE users SET state = 'active'").await;

    let told = shop.ask(path, &chat("m-7", "x")).await;
    assert_eq!(error(&told), wanted(404, "model_not_found", "invalid_request_error", no, None));
    assert_eq!(told.json()["error"]["param"], "model");
    for (path, method, status, code) in [
        ("/v1/files", "POST", 404, "endpoint_not_offered"),
        ("/elsewhere", "POST", 404, "not_found"),
        ("/v1/chat/completions", "GET", 405, "method_not_allowed"),
        ("/v1/models", "DELETE", 405, "method_not_allowed"),
    ] {
        let request = shop.world.http.request(method.parse().unwrap(), shop.world.url(path));
        let told = crate::world::Told::read(request.send().await.unwrap()).await;
        assert_eq!(error(&told), wanted(status, code, "invalid_request_error", no, None), "{method} {path}");
        assert_eq!(told.header("allow").is_some(), status == 405);
    }
    // Missing, foreign and mistyped keys.
    let mut typo = shop.key.secret.expose().clone();
    typo.pop();
    for key in ["", "sk-ant-api03-abc", "blc_pt_abc", typo.as_str()] {
        let request = shop.world.http.post(shop.world.url("/v1/messages")).json(&claude);
        let request = if key.is_empty() { request } else { request.header("x-api-key", key) };
        let told = crate::world::Told::read(request.send().await.unwrap()).await;
        assert_eq!(error(&told), wanted(401, "invalid_api_key", "authentication_error", no, Some("3600")), "{key}");
        assert!(!told.text.contains("sk-ant-api03"), "a key is never repeated");
    }
    assert_eq!(shop.maker.paid_calls(), 1);
}
