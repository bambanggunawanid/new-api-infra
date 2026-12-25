//! One customer and all the others: nobody takes a provider or a model away from everybody, uses up what belongs to all, or
//! reads what is not his (35-security.md 1, 3 and 5).

use std::time::Duration;

use blance_testkit::{Answer, ApiError, Ask, Chunks, End, Endpoint, Gate, MockModel, eventually};
use serde_json::{Value, json};
use tower::ServiceExt as _;

use crate::world::{PATIENCE, RP, Shop, Told, chat, message, responses, streamed};

/// How the makers speak when the owner's account cannot pay. A customer can write these words too.
const ABOUT_THE_ACCOUNT: [&str; 4] = [
    "Your credit balance is too low",
    "credit balance is too low",
    "You have reached your specified",
    "You have reached your API usage limits",
];

/// A provider that repeats what is wrong in a request, as real ones do, in the worst place there is: at the beginning.
fn repeats_the_words(ask: &Ask) -> Option<Answer> {
    let header = ask.call.headers.get("anthropic-beta").and_then(|value| value.to_str().ok()).unwrap_or_default();
    let all = [&ask.call.text(), header, &ask.call.query.replace("%20", " ").replace('+', " ")].join("\n");
    let words = ABOUT_THE_ACCOUNT.iter().find(|words| all.contains(**words))?;
    Some(Answer::error(ApiError::invalid(&format!("{words}: Extra inputs are not permitted"))))
}

/// Requests with these words in every place where the format lets a customer write what he wants.
fn requests_with(words: &str) -> Vec<(&'static str, Value)> {
    let mut all = Vec::new();
    let mut put = |path, body: &Value, name: &str, value: Value| {
        let mut body = body.clone();
        body[name] = value;
        all.push((path, body));
    };
    let claude = message("m-1", "halo");
    put("/v1/messages", &claude, words, json!(1));
    for (name, value) in [
        ("thinking", json!({"type": words})),
        ("output_config", json!({"effort": words})),
        ("tool_choice", json!({"type": words})),
        ("metadata", json!({"user_id": words})),
        ("service_tier", json!(words)),
        ("stop_sequences", json!([words])),
        ("system", json!(words)),
        ("tools", json!([{"name": words, "input_schema": {}}])),
    ] {
        put("/v1/messages", &claude, name, value);
    }
    let gpt = chat("m-1", "halo");
    for (name, value) in [
        ("reasoning_effort", json!(words)),
        ("verbosity", json!(words)),
        ("tool_choice", json!(words)),
        ("response_format", json!({"type": words})),
        ("stop", json!(words)),
        ("user", json!(words)),
        ("prompt_cache_retention", json!(words)),
    ] {
        put("/v1/chat/completions", &gpt, name, value);
    }
    let new = responses("m-1", "halo");
    for (name, value) in [
        ("reasoning", json!({"effort": words})),
        ("text", json!({"verbosity": words})),
        ("include", json!([words])),
        ("truncation", json!(words)),
        ("personality", json!(words)),
        ("instructions", json!(words)),
    ] {
        put("/v1/responses", &new, name, value);
    }
    all
}

#[tokio::test]
async fn security_1_words_that_a_request_brings_itself_pause_nobody() {
    let (claude, gpt) = (Shop::open().await, Shop::openai().await);
    for shop in [&claude, &gpt] {
        shop.maker.when(repeats_the_words);
        shop.world.set("limits.per_minute", json!(1_000)).await;
    }
    let neighbours = (claude.neighbour().await, gpt.neighbour().await);
    let mut arrived = 0;
    for words in ABOUT_THE_ACCOUNT {
        for (path, body) in requests_with(words) {
            let is_claude = path == "/v1/messages";
            let (shop, neighbour) = if is_claude { (&claude, &neighbours.0) } else { (&gpt, &neighbours.1) };
            let calls = shop.maker.seen().len();
            let told = shop.ask(path, &body).await;
            // Some of them we refuse ourselves. The words of the others come back from the provider.
            arrived += shop.maker.seen().len() - calls;
            assert!([200, 400, 503].contains(&told.status), "{body}: {}", told.text);
            let usual = if is_claude { message("m-1", "halo") } else { chat("m-1", "halo") };
            let other = if is_claude { "/v1/messages" } else { "/v1/chat/completions" };
            assert_eq!(shop.ask_with(neighbour, other, &usual).await.status, 200, "after {path} {body}");
        }
        // The free counter, a header and the address are ways to the provider as well.
        let count = json!({"model": "m-1", "messages": [{"role": "user", "content": words}]});
        claude.ask("/v1/messages/count_tokens", &count).await;
        let usual = message("m-1", "halo");
        claude.post("/v1/messages", &usual).header("anthropic-beta", words).send().await.unwrap();
        for space in ["%20", "+"] {
            let path = format!("/v1/messages?{}=1", words.replace(' ', space));
            assert_eq!(claude.ask(&path, &usual).await.status, 503);
        }
        assert_eq!(claude.ask_with(&neighbours.0, "/v1/messages", &usual).await.status, 200, "{words}");
    }
    assert!(arrived >= 60, "{arrived} of the requests reached the provider");
    for shop in [&claude, &gpt] {
        assert_eq!(shop.world.relay.health().providers[0].closed, None);
        shop.world.told_operators("account:", 0).await;
        // They hear of it once a day, in words that are true.
        shop.world.told_operators("repeated:", 1).await;
        shop.world.is_clean().await;
    }
    // The same words count at once when the request did not bring them.
    claude.maker.next(Answer::error(ApiError::balance_too_low()));
    assert_eq!(claude.ask("/v1/messages", &message("m-1", "halo")).await.status, 503);
    assert_eq!(claude.ask_with(&neighbours.0, "/v1/messages", &message("m-1", "halo")).await.status, 503);
    claude.world.told_operators("account:", 1).await;
}

#[tokio::test]
async fn security_1_what_one_request_provokes_takes_the_model_from_nobody() {
    // Both providers list these models, and so does our catalogue.
    let (claude, gpt) = (Shop::open().await, Shop::openai().await);
    claude.world.db.model("claude-opus-5-6", claude.provider).await;
    gpt.world.db.model("gpt-6.2-sol", gpt.provider).await;
    let lists = |shop: &Shop| shop.maker.seen().iter().filter(|call| call.path == "/v1/models").count();
    let neighbours = (claude.neighbour().await, gpt.neighbour().await);

    // An item that only the provider could have stored. The customer may even name it after the model.
    let mut body = responses("gpt-6.2-sol", "");
    let call = json!({"type": "function_call", "id": "fc_gpt-6.2-sol", "call_id": "1", "name": "a", "arguments": "{}"});
    body["input"] = json!([call, {"role": "user", "content": "halo"}]);
    gpt.maker.next(Answer::error(ApiError::item_not_found("fc_gpt-6.2-sol")));
    let told = gpt.ask("/v1/responses", &body).await;
    assert_eq!((told.status, told.header("x-should-retry")), (404, Some("false")), "{}", told.text);
    assert!(told.message().starts_with("Item with id 'fc_gpt-6.2-sol' not found."), "{}", told.message());
    assert_eq!(lists(&gpt), 0, "the provider has said where the mistake is");
    // Tools for a model without them.
    gpt.maker.next(Answer::error(ApiError::no_tools_here()));
    let told = gpt.ask("/v1/chat/completions", &chat("gpt-6.2-sol", "x")).await;
    assert_eq!((told.status, told.message().as_str()), (404, "No endpoints found that support tool use."));

    // A text that a maker refuses, in words that name the model.
    let count = "/v1/messages/count_tokens";
    let small = json!({"model": "claude-opus-5-6", "messages": [{"role": "user", "content": "x"}]});
    for (shop, model, path, body) in [
        (&gpt, "gpt-6.2-sol", "/v1/chat/completions", chat("gpt-6.2-sol", "x")),
        (&claude, "claude-opus-5-6", "/v1/messages", message("claude-opus-5-6", "x")),
        (&claude, "claude-opus-5-6", "/v1/chat/completions", chat("claude-opus-5-6", "x")),
        (&claude, "claude-opus-5-6", count, small),
    ] {
        for _ in 0..3 {
            let flagged = Answer::error(ApiError::text_flagged(model));
            if path == count {
                shop.maker.next_for(Endpoint::CountTokens, flagged);
            } else {
                shop.maker.next(flagged);
            }
            let told = shop.ask(path, &body).await;
            assert_eq!((told.status, told.code().as_str()), (403, "provider_refused"), "{path}: {}", told.text);
        }
        let neighbour = if model.starts_with("claude") { &neighbours.0 } else { &neighbours.1 };
        assert_eq!(shop.ask_with(neighbour, path, &body).await.status, 200, "{path}");
    }
    for shop in [&claude, &gpt] {
        assert_eq!(lists(shop), 2, "read once for the model, and once to try the key");
        shop.world.told_operators("named:", 1).await;
        shop.world.told_operators("route:", 0).await;
        shop.world.is_clean().await;
    }
}

#[tokio::test]
async fn security_1_requests_that_get_no_answer_do_not_close_a_provider() {
    let count = json!({"model": "m-1", "messages": [{"role": "user", "content": "x"}]});
    for maker in [MockModel::start().await, MockModel::builder().tls().start().await] {
        let shop = Shop::with(maker, "anthropic", "custom").await;
        let neighbour = shop.neighbour().await;
        // A counter that takes too long.
        let slow: Vec<_> = (0..6)
            .map(|_| {
                shop.maker.next_for(Endpoint::CountTokens, Answer::hang());
                tokio::spawn(shop.post("/v1/messages/count_tokens", &count).send())
            })
            .collect();
        eventually(PATIENCE, async || shop.maker.seen().len() == 6).await;
        shop.world.db.later(Duration::from_secs(21));
        for one in slow {
            assert_eq!(one.await.unwrap().unwrap().status(), 503);
        }
        let usual = message("m-1", "halo");
        assert_eq!(shop.ask_with(&neighbour, "/v1/messages", &usual).await.status, 200, "{}", shop.maker.url());
        // Requests that the provider ends without a word: a stream over HTTP/2, a connection of their own without.
        for _ in 0..6 {
            shop.maker.next(Answer::lost());
            let told = shop.ask("/v1/messages", &usual).await;
            assert_eq!((told.status, told.code().as_str()), (503, "provider_unreachable"), "{}", told.text);
        }
        let health = shop.world.relay.health().providers.remove(0);
        assert_eq!(health.closed, None);
        assert!(health.last_error.is_some(), "the operator can read about it");
        assert_eq!(shop.ask_with(&neighbour, "/v1/messages", &usual).await.status, 200);
        shop.world.is_clean().await;
    }
}

#[tokio::test]
async fn relay_5_5_one_broken_connection_with_many_requests_on_it_is_one_failure() {
    let shop = Shop::with(MockModel::builder().tls().start().await, "anthropic", "custom").await;
    let gate = Gate::new();
    let held = gate.clone();
    shop.maker.when(move |ask| ask.call.text().contains("wait").then(|| Answer::text("late").status_at(&held)));
    let waiting: Vec<_> =
        (0..12).map(|_| tokio::spawn(shop.post("/v1/messages", &message("m-1", "wait")).send())).collect();
    eventually(PATIENCE, async || gate.arrived() == 12).await;
    shop.maker.cut_connections();
    for one in waiting {
        assert_eq!(one.await.unwrap().unwrap().status(), 503);
    }
    let told = shop.ask("/v1/messages", &message("m-1", "the next customer")).await;
    assert_eq!(told.status, 200, "{}", told.text);
    shop.world.is_clean().await;
}

#[tokio::test]
async fn security_3_customers_who_stop_reading_end_the_answer_of_nobody_else() {
    let shop = Shop::with(MockModel::builder().tls().start().await, "anthropic", "custom").await;
    let gate = Gate::new();
    let held = gate.clone();
    shop.maker.when(move |ask| {
        let is_flood = ask.call.text().contains("flood");
        // A model writes many small pieces, and the HTTP library ends a connection on which too many of them wait.
        let flood = || Answer::long(3_000).ignoring_the_limit().chunks(Chunks::Every(8));
        Some(if is_flood { flood() } else { Answer::text("satu dua tiga").gate_after(4, &held) })
    });
    // Somebody reads on every connection to the provider.
    let neighbour = shop.neighbour().await;
    let calm = streamed(message("m-1", "a calm question"));
    let mut reading = Vec::new();
    for _ in 0..4 {
        reading.push(shop.world.post("/v1/messages", &neighbour, &calm).send().await.unwrap());
    }
    // Their answers are never read. Without a connection in between no buffer of the system hides that for a while.
    let door = blance_relay::routes(shop.world.relay.clone());
    let mut stalled = Vec::new();
    for _ in 0..8 {
        let request = http::Request::post("/v1/messages").header("authorization", shop.key.bearer());
        let request = request.body(axum::body::Body::from(streamed(message("m-1", "flood")).to_string())).unwrap();
        stalled.push(door.clone().oneshot(request).await.unwrap());
    }
    // All that may wait for them is there: the provider can send no more.
    let floods = || shop.maker.seen().into_iter().filter(|call| call.text().contains("flood"));
    let mut before = Vec::new();
    eventually(PATIENCE, || {
        let now: Vec<u64> = floods().map(|call| call.bytes_sent()).collect();
        let is_still = now.len() == 8 && now == before && now.iter().all(|bytes| *bytes >= 128 << 10);
        before = now;
        std::future::ready(is_still)
    })
    .await;
    gate.open();
    for answer in reading {
        let told = Told::read(answer).await;
        assert!(told.text.contains("message_stop"), "{}", told.text);
    }
    assert!(floods().all(|call| call.end() == End::Running), "and nobody ends theirs");
    assert_eq!(shop.maker.connections_opened(), 2);
    drop(stalled);
    shop.world.is_clean().await;
}

#[tokio::test]
async fn security_3_one_account_uses_at_most_a_quarter_of_the_token_counter() {
    let shop = Shop::open().await;
    shop.world.db.sql("UPDATE providers SET options = '{\"count_per_min\": 200}'").await;
    let neighbour = shop.neighbour().await;
    // By its bytes this request does not fit into the key's cap, so the provider is asked how large it is. It is refused
    // all the same, and costs nothing.
    let key = shop.world.db.key_with(&shop.buyer, |key| key.cap = RP(5_900)).await;
    let mut body = message("m-1", &"kata ".repeat(8_000));
    body["max_tokens"] = json!(5_000);
    shop.maker.when(|ask| (ask.endpoint == Endpoint::CountTokens).then(|| Answer::count(12_000)));
    for _ in 0..40 {
        let told = shop.ask_with(&key, "/v1/messages", &body).await;
        assert_eq!((told.status, told.code().as_str()), (402, "api_key_spend_limit_exceeded"), "{}", told.text);
    }
    let counts = shop.maker.seen().iter().filter(|call| call.path.ends_with("count_tokens")).count();
    assert_eq!((counts, shop.maker.paid_calls()), (25, 0), "a quarter of the half that customers share");
    // A request that nobody but the provider can measure has to wait, and hears why.
    let pdf = json!({"type": "base64", "media_type": "application/pdf", "data": "JVBERi0xLjQK"});
    let mut with_file = message("m-1", "x");
    with_file["messages"][0]["content"] = json!([{"type": "document", "source": pdf}]);
    let small = json!({"model": "m-1", "messages": [{"role": "user", "content": "x"}]});
    for (path, body) in [("/v1/messages", &with_file), ("/v1/messages/count_tokens", &small)] {
        let told = shop.ask(path, body).await;
        assert_eq!((told.status, told.code().as_str()), (429, "rate_limited"), "{}", told.text);
        assert!(told.message().contains("share of the token counter") && told.header("retry-after").is_some());
        assert_eq!(shop.ask_with(&neighbour, path, body).await.status, 200, "somebody else does not notice");
    }
    shop.world.db.later(Duration::from_secs(61));
    assert_eq!(shop.ask("/v1/messages", &with_file).await.status, 200);
    shop.world.is_clean().await;
}

#[tokio::test]
async fn security_3_when_all_customers_have_used_the_token_counter_the_others_hear_when_to_come_back() {
    let shop = Shop::open().await;
    // Customers may use half of it, which is one call a minute.
    shop.world.db.sql("UPDATE providers SET options = '{\"count_per_min\": 2}'").await;
    let neighbour = shop.neighbour().await;
    let small = json!({"model": "m-1", "messages": [{"role": "user", "content": "x"}]});
    assert_eq!(shop.ask("/v1/messages/count_tokens", &small).await.status, 200);
    let mut with_file = message("m-1", "x");
    let pdf = json!({"type": "base64", "media_type": "application/pdf", "data": "JVBERi0xLjQK"});
    with_file["messages"][0]["content"] = json!([{"type": "document", "source": pdf}]);
    for (path, body, status, code) in [
        ("/v1/messages/count_tokens", small, 429, "rate_limited"),
        ("/v1/messages", with_file, 503, "model_unavailable"),
    ] {
        let told = shop.ask_with(&neighbour, path, &body).await;
        assert_eq!((told.status, told.code().as_str()), (status, code), "{}", told.text);
        assert!(told.header("retry-after").is_some_and(|wait| (1..=60).contains(&wait.parse().unwrap())));
    }
    assert_eq!(shop.maker.seen().len(), 1);
}

#[tokio::test]
async fn security_5_a_refusal_for_the_cap_never_tells_what_the_account_has() {
    let shop = Shop::open().await;
    // Other keys hold nearly all of the Rp 1.000.000.
    shop.world.db.hold(&shop.key, &shop.model, 899_000).await;
    let more = shop.world.db.key_with(&shop.buyer, |key| key.cap = RP(500_000)).await;
    shop.world.db.hold(&more, &shop.model, 99_877).await;
    // This one may spend 3.000 and has spent nothing.
    let key = shop.world.db.key_with(&shop.buyer, |key| key.cap = RP(3_000)).await;
    let mut body = message("m-1", "halo");
    body["max_tokens"] = json!(8_000);
    let told = shop.ask_with(&key, "/v1/messages", &body).await;
    assert_eq!((told.status, told.code().as_str()), (402, "api_key_spend_limit_exceeded"));
    assert!(told.message().starts_with("This key has Rp 3.000 left,"), "{}", told.message());
}
