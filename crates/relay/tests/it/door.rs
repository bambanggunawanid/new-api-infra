//! The door itself: paths, the lists of models, the counter, browsers (E18).

use std::time::Duration;

use blance_testkit::{Answer, Endpoint};
use futures_util::future::join_all;
use serde_json::json;

use crate::world::{RP, Shop, Told, chat, message, responses};

// PAR-246
#[tokio::test]
async fn e18_the_two_wrong_base_addresses_work_like_the_right_one() {
    let shop = Shop::openai().await;
    for path in ["/v1/chat/completions", "/chat/completions", "/v1/v1/chat/completions"] {
        let told = shop.ask(path, &chat("m-1", "halo")).await;
        assert_eq!((told.status, shop.maker.last().path.as_str()), (200, "/v1/chat/completions"), "{path}");
    }
    assert_eq!(shop.ask("/responses", &responses("m-1", "halo")).await.status, 200);
    let claude = Shop::open().await;
    let told = claude.ask("/v1/v1/messages?beta=true", &message("m-1", "halo")).await;
    assert_eq!((told.status, claude.maker.last().query.as_str()), (200, "beta=true"));
}

#[tokio::test]
async fn par_250_a_key_counts_in_both_headers_on_every_path() {
    let shop = Shop::openai().await;
    let (key, chat) = (shop.key.secret.expose().as_str(), chat("m-1", "halo"));
    let ask = async |path: &str, headers: &[(&str, &str)]| {
        let (http, url) = (&shop.world.http, shop.world.url(path));
        let mut request = if path.contains("models") { http.get(url) } else { http.post(url).json(&chat) };
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        Told::read(request.send().await.unwrap()).await.status
    };
    let bearer = format!("Bearer {key}");
    let other = shop.world.db.key(&shop.buyer).await;
    for path in ["/v1/chat/completions", "/v1/models", "/v1/models/m-1"] {
        assert_eq!(ask(path, &[("x-api-key", key)]).await, 200, "{path}");
        assert_eq!(ask(path, &[("authorization", &bearer)]).await, 200, "{path}");
        // Some programs always send a credential of their own beside it. Ours is the one with our form.
        assert_eq!(ask(path, &[("x-api-key", key), ("authorization", "Bearer sk-ant-api03-x")]).await, 200, "{path}");
        assert_eq!(ask(path, &[("x-api-key", other.secret.expose()), ("authorization", &bearer)]).await, 401, "{path}");
    }
}

#[tokio::test]
async fn e18_embeddings_are_paid_by_their_input_and_have_no_limit() {
    let shop = Shop::openai().await;
    let new = shop.world.db.model_with("embed-1", shop.provider, |new| {
        (new.embedding, new.max_output, new.default_output) = (true, 0, 0);
    });
    new.await;
    for input in [json!("halo"), json!(["halo", "dunia"]), json!([1, 2, 3])] {
        let told = shop.ask("/v1/embeddings", &json!({"model": "embed-1", "input": input})).await;
        assert_eq!(told.status, 200, "{}", told.text);
        assert!(told.json()["data"][0]["embedding"].is_array() || told.json()["data"][0]["embedding"].is_string());
        assert!(!told.headers.contains_key("x-blance-max-tokens"));
        let sent = shop.maker.last().json();
        assert_eq!((sent["input"].clone(), sent.get("store")), (input, None));
        assert!(sent["user"].as_str().unwrap().len() >= 32, "our name for the customer");
        let row = shop.world.row(told.id).await;
        assert_eq!((row.output, row.endpoint.as_str()), (0, "embeddings"));
        assert!(row.cost > RP(0) && row.input > 0);
    }
    // A model that talks makes no embeddings, and the other way round. The refusal says where it works.
    let told = shop.ask("/v1/embeddings", &json!({"model": "m-1", "input": "x"})).await;
    assert_eq!((told.status, told.code().as_str()), (400, "feature_not_offered"));
    assert!(told.message().contains("/v1/chat/completions"), "{}", told.message());
    let told = shop.ask("/v1/chat/completions", &chat("embed-1", "x")).await;
    assert!(told.message().contains("/v1/embeddings"), "{}", told.message());
    shop.world.is_clean().await;
}

// PAR-252, PAR-254, PAR-255
#[tokio::test]
async fn e18_the_list_of_models_satisfies_both_families_and_needs_no_credit() {
    let shop = Shop::open().await;
    let db = &shop.world.db;
    db.model("m-2", shop.provider).await;
    db.sql("UPDATE models SET features = json_insert(features, '$[#]', 'gift') WHERE slug = 'm-2'").await;
    let get = async |path: &str, key: &str, version: bool| {
        let request = shop.world.http.get(shop.world.url(path)).bearer_auth(key);
        let request = if version { request.header("anthropic-version", "2023-06-01") } else { request };
        Told::read(request.send().await.unwrap()).await
    };
    let key = shop.key.secret.expose().as_str();
    let told = get("/v1/models", key, false).await;
    assert_eq!(told.status, 200, "{}", told.text);
    let list = told.json();
    let ids: Vec<&str> = list["data"].as_array().unwrap().iter().map(|m| m["id"].as_str().unwrap()).collect();
    assert_eq!(ids, ["m-1", "m-2"]);
    let first = &list["data"][0];
    assert_eq!((list["object"].as_str(), list["has_more"].as_bool()), (Some("list"), Some(false)));
    assert_eq!((first["object"].as_str(), first["type"].as_str()), (Some("model"), Some("model")));
    assert!(first["created"].is_i64() && first["created_at"].is_string() && first["display_name"].is_string());

    let one = get("/v1/models/m-2", key, false).await;
    assert_eq!((one.status, one.json()["id"].as_str()), (200, Some("m-2")));
    assert_eq!(get("/models/m-2", key, false).await.status, 200);
    for (path, version, kind) in
        [("/v1/models/m-9", false, "invalid_request_error"), ("/v1/models/m-9", true, "not_found_error")]
    {
        let told = get(path, key, version).await;
        assert_eq!((told.status, told.json()["error"]["type"].as_str()), (404, Some(kind)), "{}", told.text);
    }
    // Only what the key may use is listed.
    db.sql("UPDATE api_keys SET models = '[\"m-2\"]'").await;
    assert_eq!(get("/v1/models", key, false).await.json()["data"].as_array().unwrap().len(), 1);
    assert_eq!(get("/v1/models/m-1", key, false).await.status, 404);
    db.sql("UPDATE api_keys SET models = NULL").await;

    // Nothing left: the list still answers, a request does not.
    let poor = db.customer("ben").await;
    let poor_key = db.key(&poor).await;
    let told = get("/v1/models", poor_key.secret.expose(), false).await;
    assert_eq!((told.status, told.json()["data"].as_array().unwrap().len()), (200, 2));
    let told = Told::read(shop.world.post("/v1/messages", &poor_key, &message("m-1", "x")).send().await.unwrap()).await;
    assert_eq!((told.status, told.code().as_str()), (402, "credit_balance_exhausted"));
    assert_eq!(get("/v1/models", "sk-other", false).await.status, 401);
}

// PAR-247
#[tokio::test]
async fn e18_the_token_counter_is_free_and_forwards_the_bytes() {
    let shop = Shop::open().await;
    let body = json!({"model": "m-1", "messages": [{"role": "user", "content": "halo"}], "tools": []});
    shop.maker.next_for(Endpoint::CountTokens, Answer::count(4_321));
    let told = shop.ask("/v1/messages/count_tokens", &body).await;
    assert_eq!((told.status, told.json()["input_tokens"].as_u64()), (200, Some(4_321)));
    assert_eq!(shop.maker.last().json(), body, "nothing is put in");
    assert_eq!(shop.world.db.one::<i64>("SELECT count(*) FROM requests").await, 0);

    // 30 a minute, of its own, also when they come all at once.
    let rest = join_all((0..60).map(|_| shop.ask("/v1/messages/count_tokens", &body))).await;
    assert_eq!(rest.iter().filter(|told| told.status == 200).count(), 29);
    let told = shop.ask("/v1/messages/count_tokens", &body).await;
    assert_eq!((told.status, told.code().as_str()), (429, "rate_limited"));
    assert!(told.header("retry-after").is_some());
    assert_eq!(shop.ask("/v1/messages", &message("m-1", "halo")).await.status, 200, "requests are counted apart");
    shop.world.db.later(Duration::from_secs(61));
    assert_eq!(shop.ask("/v1/messages/count_tokens", &body).await.status, 200);

    // It needs a balance, and a model that has a counter.
    let poor = shop.world.db.customer("ben").await;
    let poor_key = shop.world.db.key(&poor).await;
    let told = Told::read(shop.world.post("/v1/messages/count_tokens", &poor_key, &body).send().await.unwrap()).await;
    assert_eq!(told.status, 402);
    let gpt = Shop::openai().await;
    let told = gpt.ask("/v1/messages/count_tokens", &body).await;
    assert_eq!((told.status, told.code().as_str()), (400, "feature_not_offered"), "{}", told.text);
    assert_eq!(gpt.maker.seen().len(), 0);
}

// PAR-257
#[tokio::test]
async fn e18_browsers_may_ask_from_anywhere() {
    let shop = Shop::open().await;
    for path in ["/v1/messages", "/v1/anything", "/chat/completions"] {
        let request = shop.world.http.request(reqwest::Method::OPTIONS, shop.world.url(path));
        let told = Told::read(request.header("origin", "https://app.example").send().await.unwrap()).await;
        assert_eq!((told.status, told.text.as_str()), (204, ""));
        for (name, value) in [
            ("access-control-allow-origin", "*"),
            ("access-control-allow-methods", "GET, POST, OPTIONS"),
            ("access-control-allow-headers", "authorization, *"),
            ("access-control-max-age", "86400"),
        ] {
            assert_eq!(told.header(name), Some(value), "{path}");
        }
        assert!(!told.headers.contains_key("access-control-allow-credentials"));
    }
    let good = shop.ask("/v1/messages", &message("m-1", "halo")).await;
    let bad = shop.ask("/v1/messages", &json!({})).await;
    for told in [good, bad] {
        assert_eq!(told.header("access-control-allow-origin"), Some("*"));
        let shown = told.header("access-control-expose-headers").unwrap();
        for name in
            ["request-id", "x-request-id", "retry-after", "x-should-retry", "x-blance-max-tokens", "x-blance-ignored"]
        {
            assert!(shown.split(", ").any(|one| one == name), "{name}");
        }
    }
    for method in [reqwest::Method::GET, reqwest::Method::HEAD] {
        let told = shop.world.http.request(method, shop.world.url("/api/hello")).send().await.unwrap();
        assert_eq!(told.status(), 200, "coding tools warm up their connection with this");
    }
}

#[tokio::test]
async fn relay_5_2_an_answer_never_depends_on_the_accept_header() {
    let shop = Shop::openai().await;
    let request = shop.post("/v1/chat/completions", &chat("m-1", "halo")).header("accept", "text/event-stream");
    let told = Told::read(request.send().await.unwrap()).await;
    assert_eq!(told.header("content-type"), Some("application/json"));
    assert!(told.json()["choices"].is_array());
}
