//! E12 with recorded requests, and E08 and E18 as every program sees them, without any program of others.

use std::time::Duration;

use blance_testkit::recorded::{CLAUDE_CODE, CODEX_ADDITIONAL_TOOLS, CODEX_TOOLS, Recorded};
use blance_testkit::{Answer, plain_client};
use reqwest::Method;
use serde_json::{Value, json};

use crate::common::{CLAUDE, EMBEDDING, HAIKU, PATIENCE, Shop, chat, hi};

async fn ask(shop: &Shop, method: Method, path: &str, headers: &[(&str, &str)], body: Option<&Value>) -> (u16, Value) {
    let mut request = plain_client().request(method, format!("{}{path}", shop.front.url()));
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    if let Some(body) = body {
        request = request.header("content-type", "application/json").body(body.to_string());
    }
    let answer = request.timeout(PATIENCE).send().await.unwrap();
    let status = answer.status().as_u16();
    (status, serde_json::from_str(&answer.text().await.unwrap()).unwrap_or_default())
}

#[tokio::test]
async fn e12_recorded_requests_of_claude_code_and_codex_go_through_the_finished_server_unchanged() {
    let shop = Shop::open().await;
    for text in [CLAUDE_CODE, CODEX_TOOLS, CODEX_ADDITIONAL_TOOLS] {
        let recorded = Recorded::read(text);
        // A name of the recording that is not in the list of today.
        let mut body = recorded.body.clone();
        if body["model"] == "gpt-6.1-sol" {
            body["model"] = "gpt-6.2-sol".into();
        }
        let mut request = plain_client()
            .post(format!("{}{}", shop.front.url(), recorded.path))
            .header("authorization", shop.key.bearer())
            .body(body.to_string());
        for (name, value) in recorded.own_headers() {
            if name != "content-encoding" {
                request = request.header(name, value);
            }
        }
        shop.model().next(Answer::text("Siap.").think(20));
        let answer = request.send().await.unwrap();
        assert_eq!(answer.status(), 200, "{}: {}", recorded.path, answer.text().await.unwrap());
        assert!(answer.text().await.unwrap().contains("Siap."));
    }
    assert_eq!(shop.is_honest(), 3);
    shop.is_clean().await;
}

#[tokio::test]
async fn e18_an_empty_account_reads_the_list_of_models_and_browsers_may_ask() {
    let shop = Shop::open().await;
    let empty = shop.customer("ben", 0, 1_000).await;
    let bearer = empty.bearer();
    let (status, list) = ask(&shop, Method::GET, "/v1/models", &[("authorization", &bearer)], None).await;
    assert_eq!(status, 200);
    let ids: Vec<&str> = list["data"].as_array().unwrap().iter().map(|model| model["id"].as_str().unwrap()).collect();
    assert!(ids.contains(&CLAUDE) && ids.contains(&EMBEDDING), "{ids:?}");
    // One entry fits both families.
    let one = &list["data"][0];
    assert_eq!((&one["object"], &one["type"]), (&json!("model"), &json!("model")));
    assert!(one["created"].is_i64() && one["created_at"].is_string() && one["display_name"].is_string());
    let (status, found) =
        ask(&shop, Method::GET, &format!("/v1/models/{CLAUDE}"), &[("x-api-key", empty.secret.expose())], None).await;
    assert_eq!((status, found["id"].as_str()), (200, Some(CLAUDE)));
    // Asking a model is another matter.
    let (status, no) = ask(&shop, Method::POST, "/v1/messages", &[("authorization", &bearer)], Some(&hi(CLAUDE))).await;
    assert_eq!((status, no["error"]["details"]["error_code"].as_str()), (402, Some("credit_balance_exhausted")));
    // Before a browser asks, it asks whether it may.
    for path in ["/v1/messages", "/v1/chat/completions", "/v1/models", "/v1/embeddings"] {
        let answer = plain_client()
            .request(Method::OPTIONS, format!("{}{path}", shop.front.url()))
            .header("origin", "https://app.example.com")
            .header("access-control-request-method", "POST")
            .header("access-control-request-headers", "authorization, content-type")
            .send()
            .await
            .unwrap();
        assert_eq!(
            (answer.status().as_u16(), &answer.headers()["access-control-allow-origin"]),
            (204, &"*".parse().unwrap())
        );
    }
    assert_eq!(shop.paid().len(), 0);
}

#[tokio::test]
async fn e18_wrong_base_addresses_the_counter_and_embeddings_work_through_the_front_door() {
    let shop = Shop::open().await;
    let bearer = shop.key.bearer();
    let key = [("authorization", bearer.as_str())];
    let gpt = chat("gpt-5.4-mini");
    for (path, body) in [
        ("/v1/v1/messages", hi(HAIKU)),
        ("/v1/v1/chat/completions", gpt.clone()),
        ("/chat/completions", gpt),
        ("/responses", json!({"model": "gpt-5.4-mini", "input": "Halo"})),
        ("/embeddings", json!({"model": EMBEDDING, "input": "Halo"})),
        ("/v1/embeddings", json!({"model": EMBEDDING, "input": ["Halo", "dunia"], "dimensions": 4})),
    ] {
        let (status, told) = ask(&shop, Method::POST, path, &key, Some(&body)).await;
        assert_eq!(status, 200, "{path}: {told}");
    }
    for path in ["/models", "/v1/v1/models", "/models/claude-haiku-5-5"] {
        assert_eq!(ask(&shop, Method::GET, path, &key, None).await.0, 200, "{path}");
    }
    let paid = shop.paid().len();
    let count = json!({"model": CLAUDE, "messages": [{"role": "user", "content": "Halo"}]});
    let (status, told) = ask(&shop, Method::POST, "/v1/messages/count_tokens", &key, Some(&count)).await;
    assert_eq!((status, told["input_tokens"].as_u64()), (200, Some(25)));
    assert_eq!(shop.paid().len(), paid, "counting is free");
    shop.is_clean().await;
    assert_eq!(shop.stack.db.one::<i64>("SELECT count(*) FROM requests").await, 6);
}

#[tokio::test]
async fn e08_a_lowered_answer_that_was_cut_is_followed_by_one_refusal_that_says_why() {
    let shop = Shop::open().await;
    let key = shop.customer("ben", 61_000, 60_000).await;
    let bearer = key.bearer();
    let mut body = hi(CLAUDE);
    body["max_tokens"] = json!(64_000);
    shop.model().always(Answer::long(64_000));
    let send = async || ask(&shop, Method::POST, "/v1/messages", &[("authorization", &bearer)], Some(&body)).await;
    let (status, told) = send().await;
    assert_eq!((status, told["stop_reason"].as_str()), (200, Some("max_tokens")));
    let limit = shop.paid()[0].json()["max_tokens"].as_u64().unwrap();
    assert!((4_096..64_000).contains(&limit), "{limit}");
    let (status, told) = send().await;
    let message = told["error"]["message"].as_str().unwrap();
    assert_eq!((status, message.starts_with("Your last answer was cut at ")), (402, true), "{told}");
    assert_eq!(shop.paid().len(), 1);
    // Two minutes later it is a new wish.
    shop.stack.advance(Duration::from_secs(121)).await;
    assert_eq!(send().await.0, 200);
    shop.is_clean().await;
}
