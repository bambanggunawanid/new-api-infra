//! Recorded requests of real programs reach the provider unchanged but for the listed changes, with only the listed
//! headers (E12).

use blance_testkit::recorded::{CLAUDE_CODE, CODEX_ADDITIONAL_TOOLS, CODEX_TOOLS, Recorded};
use blance_testkit::{Answer, Call, OWNER_HEADERS};
use serde_json::Value;

use crate::world::{RP, Shop, Told, chat, id_of, message, responses, streamed};

/// Bodies of the four SDKs: path, body.
const SDKS: &[(&str, &str)] = &[
    ("/v1/messages", include_str!("../../../wire/tests/fixtures/requests/messages-node.json")),
    ("/v1/messages", include_str!("../../../wire/tests/fixtures/requests/messages-python-beta.json")),
    ("/v1/messages", include_str!("../../../wire/tests/fixtures/requests/messages-python-stream.json")),
    ("/v1/messages/count_tokens", include_str!("../../../wire/tests/fixtures/requests/count_tokens-python.json")),
    ("/v1/chat/completions", include_str!("../../../wire/tests/fixtures/requests/chat-node.json")),
    ("/v1/chat/completions", include_str!("../../../wire/tests/fixtures/requests/chat-node-stream.json")),
    ("/v1/chat/completions", include_str!("../../../wire/tests/fixtures/requests/chat-python-stream.json")),
    ("/v1/responses", include_str!("../../../wire/tests/fixtures/requests/responses-node.json")),
    ("/v1/responses", include_str!("../../../wire/tests/fixtures/requests/responses-python.json")),
    ("/v1/responses", include_str!("../../../wire/tests/fixtures/requests/responses-python-stream.json")),
    ("/v1/embeddings", include_str!("../../../wire/tests/fixtures/requests/embeddings-node.json")),
    ("/v1/embeddings", include_str!("../../../wire/tests/fixtures/requests/embeddings-python-float.json")),
];

/// What core may set in a body. Everything else must arrive as it was sent, in the same order.
const SET_BY_CORE: &[&str] = &[
    "metadata",
    "max_completion_tokens",
    "max_output_tokens",
    "store",
    "service_tier",
    "stream_options",
    "safety_identifier",
    "prompt_cache_key",
    "user",
];

/// What a provider gets to see of the headers of a request.
const PASS: &[&str] = &[
    "host",
    "content-type",
    "content-length",
    "accept",
    "accept-encoding",
    "user-agent",
    "x-api-key",
    "authorization",
    "anthropic-version",
    "anthropic-beta",
    "openai-beta",
    "session-id",
    "thread-id",
    "originator",
];

/// And what a customer gets to see of the headers of an answer.
const ANSWERED: &[&str] = &[
    "content-type",
    "content-length",
    "transfer-encoding",
    "cache-control",
    "x-accel-buffering",
    "date",
    "request-id",
    "x-request-id",
    "server-timing",
    "access-control-allow-origin",
    "access-control-expose-headers",
    "x-blance-max-tokens",
    "x-blance-ignored",
    "x-should-retry",
    "retry-after",
];

/// The body without what core may set, as text, so that order and numbers count.
fn rest(body: &Value) -> String {
    let mut body = body.clone();
    let fields = body.as_object_mut().unwrap();
    for name in SET_BY_CORE {
        fields.shift_remove(*name);
    }
    body.to_string()
}

/// Only the listed headers, our key instead of the customer's, and nothing of the network in between.
fn is_private(shop: &Shop, call: &Call) {
    for (name, value) in &call.headers {
        let is_codex = ["x-codex-", "x-openai-internal-codex-"].iter().any(|family| name.as_str().starts_with(family));
        let is_listed = PASS.contains(&name.as_str()) || is_codex;
        assert!(is_listed, "{name}: {value:?} must not reach a provider");
        assert!(!value.to_str().unwrap_or("").contains(shop.key.secret.expose()), "{name} has the customer's key");
    }
    assert!(call.header("user-agent").unwrap().starts_with("blance-server/"));
    assert_eq!(call.header("accept-encoding").as_deref(), Some("identity"), "packed answers come in lumps");
}

fn has_only_listed_headers(told: &Told) {
    for (name, value) in &told.headers {
        assert!(ANSWERED.contains(&name.as_str()), "{name}: {value:?} must not reach a customer");
        for (_, owner) in OWNER_HEADERS {
            assert_ne!(value.to_str().unwrap(), *owner);
        }
    }
}

/// A shop that sells the models of the recorded requests under their own names.
async fn shop_for(is_openai: bool, models: &[&str]) -> Shop {
    let shop = if is_openai { Shop::openai().await } else { Shop::open().await };
    for slug in models {
        shop.world
            .db
            .model_with(slug, shop.provider, |new| {
                new.max_output = 128_000;
                new.embedding = slug.starts_with("text-embedding");
                if new.embedding {
                    (new.max_output, new.default_output) = (0, 0);
                }
                new.features.extend(["forced_tools", "mid_system", "json"].map(str::to_owned));
            })
            .await;
    }
    shop
}

// PAR-192, PAR-253
#[tokio::test]
async fn e12_requests_of_the_four_sdks_arrive_as_they_were_sent() {
    let anthropic = shop_for(false, &["claude-sonnet-5-6"]).await;
    let openai = shop_for(true, &["gpt-5.4-mini", "gpt-6.2-sol", "text-embedding-3-small"]).await;
    for (path, text) in SDKS {
        let shop = if path.starts_with("/v1/messages") { &anthropic } else { &openai };
        let body: Value = serde_json::from_str(text).unwrap();
        // The bytes themselves, not a new spelling of them.
        let request = shop.world.http.post(shop.world.url(path)).body((*text).to_owned());
        let request = request
            .header("content-type", "application/json")
            .header("accept", "application/json")
            .header("accept-encoding", "gzip, deflate")
            .header("x-stainless-lang", "python")
            .header("x-stainless-retry-count", "0")
            .header("sec-fetch-mode", "cors")
            .header("cookie", "a=b")
            .header("x-forwarded-for", "198.51.100.1")
            .header("openai-organization", "org-x")
            .header("anthropic-workspace-id", "wrkspc_x")
            .header("anthropic-version", "2026-10-21")
            .header("authorization", shop.key.bearer());
        let told = Told::read(request.send().await.unwrap()).await;
        assert_eq!((told.status, told.broken), (200, false), "{path} {text}: {}", told.text);
        has_only_listed_headers(&told);
        let call = shop.maker.last();
        is_private(shop, &call);
        assert_eq!(rest(&call.json()), rest(&body), "{path}");
        if *path == "/v1/messages" && body.get("metadata").is_none() {
            // Our own name for the customer is put in front; every other byte is the customer's.
            let sent = call.text();
            let added = sent.find(r#""metadata""#).unwrap();
            let end = added + sent[added..].find('}').unwrap() + 2;
            assert_eq!(format!("{}{}", &sent[..added], &sent[end..]), *text);
        }
        if *path != "/v1/messages/count_tokens" {
            assert_eq!(shop.world.row(told.id).await.state, "ok");
        }
    }
    for shop in [&anthropic, &openai] {
        assert!(shop.maker.refused().is_empty(), "{:?}", shop.maker.refused());
        shop.world.is_clean().await;
    }
}

// PAR-281
#[tokio::test]
async fn e12_claude_code_and_codex_arrive_as_they_were_sent() {
    let claude = Recorded::read(CLAUDE_CODE);
    let codex = [CODEX_TOOLS, CODEX_ADDITIONAL_TOOLS].map(Recorded::read);
    let slug = |said: &Recorded| said.body["model"].as_str().unwrap().to_owned();
    let anthropic = shop_for(false, &[&slug(&claude)]).await;
    let openai = shop_for(true, &codex.each_ref().map(slug).each_ref().map(String::as_str)).await;
    for (shop, said) in [(&anthropic, &claude), (&openai, &codex[0]), (&openai, &codex[1])] {
        shop.maker.next(Answer::text("satu dua").think(40));
        let mut request = shop.post(&said.path, &said.body);
        for (name, value) in said.own_headers() {
            request = request.header(name, value);
        }
        let told = Told::read(request.send().await.unwrap()).await;
        assert_eq!((told.status, told.broken), (200, false), "{}", told.text);
        has_only_listed_headers(&told);
        let call = shop.maker.last();
        is_private(shop, &call);
        assert_eq!(rest(&call.json()), rest(&said.body));
        assert_eq!(told.text.len() as u64, call.bytes_sent(), "the answer passes as it is");
        let row = shop.world.row(told.id).await;
        assert_eq!((row.sums(), row.thinking), (("ok", 25, 42, 67), 40), "thinking is paid even where it is not shown");
    }
    assert_eq!(anthropic.maker.last().query, "beta=true");
    let betas = anthropic.maker.last().header("anthropic-beta").unwrap();
    let own = claude.own_headers().into_iter().find(|(name, _)| name == "anthropic-beta").unwrap().1;
    assert!(betas.starts_with(&own) && betas.contains("thinking-token-count-2026-05-13"), "{betas}");
    assert!(anthropic.maker.refused().is_empty() && openai.maker.refused().is_empty());
}

#[tokio::test]
async fn security_2_customers_are_kept_apart_at_the_provider() {
    let shop = Shop::openai().await;
    let other = shop.world.db.customer_with("ben", |new| new.credit = RP(100_000)).await;
    let other_key = shop.world.db.key(&other).await;
    let mut body = chat("m-1", "halo");
    let mut seen = Vec::new();
    for (key, cache) in [(&shop.key, None), (&shop.key, Some("a")), (&other_key, None), (&other_key, Some("a"))] {
        body["prompt_cache_key"] = cache.into();
        body["safety_identifier"] = "someone-else".into();
        let told = Told::read(shop.world.post("/v1/chat/completions", key, &body).send().await.unwrap()).await;
        assert_eq!(told.status, 200, "{}", told.text);
        let sent = shop.maker.last().json();
        let field = |name: &str| sent[name].as_str().unwrap().to_owned();
        seen.push((field("safety_identifier"), field("prompt_cache_key")));
        assert_eq!((sent["store"].as_bool(), sent["service_tier"].as_str()), (Some(false), Some("default")));
    }
    assert_eq!(seen[0].0, seen[1].0, "one customer has one name");
    assert_ne!(seen[0].0, seen[2].0);
    let mut caches: Vec<&String> = seen.iter().map(|(_, cache)| cache).collect();
    caches.sort();
    caches.dedup();
    assert_eq!(caches.len(), 4, "the same word of two customers is not the same cache");
    let all = shop.maker.seen().iter().map(Call::text).collect::<String>();
    assert!(!all.contains(&shop.buyer.id.to_string()) && !all.contains("someone-else"));
}

// PAR-270
#[tokio::test]
async fn relay_5_8_what_is_not_sent_is_named_and_the_numbers_are_hidden_when_nobody_asked() {
    let shop = Shop::openai().await;
    let mut body = streamed(chat("m-1", "halo"));
    body["store"] = true.into();
    let told = shop.ask("/v1/chat/completions", &body).await;
    assert_eq!(told.header("x-blance-ignored"), Some("store"));
    assert_eq!(shop.maker.last().json()["store"], false);
    assert!(!told.text.contains("prompt_tokens") && told.text.ends_with("data: [DONE]\n\n"), "{}", told.text);
    assert_eq!(shop.world.row(told.id).await.sums(), ("ok", 25, 5, 30), "charged all the same");
    body["stream_options"] = serde_json::json!({"include_usage": true});
    let told = shop.ask("/v1/chat/completions", &body).await;
    assert!(told.text.contains(r#""prompt_tokens":25"#));
}

#[tokio::test]
async fn relay_5_8_other_makers_get_only_the_fields_they_know() {
    let maker = blance_testkit::MockModel::builder().other_maker().start().await;
    let shop = Shop::with(maker, "openai", "deepseek").await;
    for stream in [false, true] {
        let body = if stream { streamed(chat("m-1", "halo")) } else { chat("m-1", "halo") };
        let told = shop.ask("/v1/chat/completions", &body).await;
        assert_eq!(told.status, 200, "{}", told.text);
        let sent = shop.maker.last().json();
        assert_eq!((sent["max_tokens"].as_u64(), sent.get("max_completion_tokens")), (Some(100), None));
        assert_eq!(sent.get("store").or(sent.get("safety_identifier")), None);
        assert_eq!(shop.world.row(told.id).await.sums(), ("ok", 25, 5, 30));
    }
    // It has no Responses endpoint, and the refusal says what works.
    let told = shop.ask("/v1/responses", &responses("m-1", "halo")).await;
    assert_eq!((told.status, told.code().as_str()), (400, "feature_not_offered"));
    assert!(told.message().contains("/v1/chat/completions"), "{}", told.message());
    assert!(shop.maker.refused().is_empty(), "{:?}", shop.maker.refused());
}

// PAR-252
#[tokio::test]
async fn relay_5_1_the_customer_s_version_beta_and_bytes_stay() {
    let shop = Shop::open().await;
    let mut request = shop.post("/v1/messages", &message("m-1", "halo"));
    request = request.header("anthropic-version", "2023-06-01").header("anthropic-beta", "x-1, y-2");
    let answer = request.send().await.unwrap();
    shop.world.row(id_of(&answer)).await;
    let call = shop.maker.last();
    assert_eq!(call.header("anthropic-version").as_deref(), Some("2023-06-01"));
    assert_eq!(call.header("anthropic-beta").as_deref(), Some("x-1, y-2,thinking-token-count-2026-05-13"));
    // Without a version the oldest one counts, as before there were any.
    shop.ask("/v1/messages", &message("m-1", "halo")).await;
    assert_eq!(shop.maker.last().header("anthropic-version").as_deref(), Some("2023-06-01"));
}
