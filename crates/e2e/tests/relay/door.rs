//! What else stands behind the API's door: models, the token counter, wrong base addresses, browsers, embeddings (E18).

use blance_e2e::{chat, messages, responses, with};
use blance_testkit::{Answer, Endpoint};
use serde_json::json;

use crate::{CHAT, COUNT, MESSAGES, RESPONSES, RP, Shop, gpt};

#[tokio::test]
async fn e18_the_list_of_models_fits_both_families_and_needs_no_credit() {
    let shop = Shop::open().await;
    let ben = shop.customer_with_credit("ben", 0).await;
    let poor = shop.caller(&shop.db.key(&ben.buyer).await);
    for caller in [&shop.caller, &poor] {
        let list = caller.get("/v1/models").await.json();
        let one = &list["data"][0];
        let ids: Vec<&str> = list["data"].as_array().unwrap().iter().map(|m| m["id"].as_str().unwrap()).collect();
        assert!(ids == ["gpt-1", "small-1"] || ids == ["small-1", "gpt-1"], "{ids:?}");
        assert_eq!((list["object"].as_str(), list["has_more"].as_bool()), (Some("list"), Some(false)));
        assert_eq!((one["object"].as_str(), one["type"].as_str()), (Some("model"), Some("model")));
        assert!(one["created"].is_i64() && one["created_at"].is_string() && one["display_name"] == one["id"]);
        assert_eq!(caller.get("/v1/models/small-1").await.json()["id"], "small-1");
        assert_eq!(caller.get("/models").await.status, 200, "without the /v1 of the address too");
        assert_eq!(caller.get("/models/gpt-1").await.json()["id"], "gpt-1");
        assert_eq!(caller.get("/v1/v1/models").await.json(), list);
    }
    assert_eq!(shop.caller.get("/v1/models/nothing").await.refusal(), (404, "model_not_found".to_owned()));
    assert_eq!(poor.ask(MESSAGES, &messages("halo")).await.refusal(), (402, "credit_balance_exhausted".to_owned()));
}

#[tokio::test]
async fn e18_counting_is_free_the_wrong_addresses_work_and_embeddings_pay_their_input() {
    let shop = Shop::with(async |stack, openai| {
        let new = stack.db.model_with("embed-1", openai, |new| {
            (new.embedding, new.max_output, new.default_output) = (true, 0, 0);
        });
        new.await;
    })
    .await;
    // The counter: the bytes go on as they are, and nothing is charged.
    let body = json!({"model": "small-1", "messages": [{"role": "user", "content": "halo"}], "tools": []});
    shop.maker().next_for(Endpoint::CountTokens, Answer::count(4_321));
    let told = shop.ask(COUNT, &body).await;
    assert_eq!((told.status, told.json()["input_tokens"].as_u64()), (200, Some(4_321)));
    assert_eq!(shop.maker().last().text(), body.to_string());
    assert_eq!(shop.db.one::<i64>("SELECT count(*) FROM requests").await, 0);
    let told = shop.ask(COUNT, &gpt(body)).await;
    assert_eq!(told.refusal(), (400, "feature_not_offered".to_owned()));

    // The base addresses that people get wrong.
    for (path, right, body) in [
        ("/chat/completions", CHAT, gpt(chat("halo"))),
        ("/v1/v1/chat/completions", CHAT, gpt(chat("halo"))),
        ("/responses", RESPONSES, gpt(responses("halo"))),
        ("/v1/v1/messages", MESSAGES, messages("halo")),
    ] {
        let told = shop.ask(path, &body).await;
        assert_eq!((told.status, shop.maker().last().path.as_str()), (200, right), "{path}: {}", told.text);
        shop.row(told.id()).await;
    }
    assert_eq!(
        shop.ask("/v1/images/generations", &chat("x")).await.refusal(),
        (404, "endpoint_not_offered".to_owned())
    );

    for input in [json!("halo"), json!(["halo", "dunia"]), json!([1, 2, 3])] {
        let told = shop.ask("/v1/embeddings", &json!({"model": "embed-1", "input": input})).await;
        assert_eq!(told.status, 200, "{}", told.text);
        let row = shop.row(told.id()).await;
        assert!(row.output == 0 && row.input > 0 && row.cost == RP(row.input), "{row:?}");
        let short = shop.ask("/embeddings", &json!({"model": "embed-1", "input": input})).await;
        assert_eq!((short.status, shop.maker().last().path.as_str()), (200, "/v1/embeddings"));
        shop.row(short.id()).await;
    }
    let told = shop.ask("/v1/embeddings", &with(json!({"input": "x"}), "model", "gpt-1")).await;
    assert_eq!(told.refusal(), (400, "feature_not_offered".to_owned()));
    shop.is_clean().await;
}

#[tokio::test]
async fn e18_browsers_may_ask_from_anywhere_and_coding_tools_warm_up() {
    let shop = Shop::open().await;
    for path in [MESSAGES, "/v1/anything", "/chat/completions"] {
        let request = shop.caller.request(http::Method::OPTIONS, path).header("origin", "https://app.example");
        let answer = request.send().await.unwrap();
        assert_eq!(answer.status(), 204);
        for (name, value) in [
            ("access-control-allow-origin", "*"),
            ("access-control-allow-methods", "GET, POST, OPTIONS"),
            ("access-control-allow-headers", "authorization, *"),
            ("access-control-max-age", "86400"),
        ] {
            assert_eq!(answer.headers()[name], value, "{path}");
        }
        assert!(!answer.headers().contains_key("access-control-allow-credentials"));
    }
    let bad = shop.ask(MESSAGES, &json!({})).await;
    assert_eq!((bad.status, bad.header("access-control-allow-origin")), (400, Some("*")));
    assert!(bad.header("access-control-expose-headers").unwrap().contains("request-id"));
    for method in [http::Method::GET, http::Method::HEAD] {
        assert_eq!(shop.caller.request(method, "/api/hello").send().await.unwrap().status(), 200);
    }
}
