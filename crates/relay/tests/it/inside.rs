//! What other parts of the service ask the model API for: the page "Try", the bot, the operators' console, the jobs.

use std::time::Duration;

use axum::body::Body;
use blance_common::{Id, Tgl};
use blance_relay::AskError;
use blance_testkit::{Answer, ApiError, Gate, MockModel, serve};
use bytes::Bytes;
use http::Response;
use http_body_util::BodyExt as _;
use serde_json::{Value, json};

use crate::world::{PATIENCE, RP, Shop, events, message, streamed};

async fn text(answer: Response<Body>) -> (u16, String) {
    let status = answer.status().as_u16();
    let bytes = answer.into_body().collect().await.unwrap().to_bytes();
    (status, String::from_utf8(bytes.to_vec()).unwrap())
}

fn bytes(body: &Value) -> Bytes {
    body.to_string().into()
}

#[tokio::test]
async fn par_099_the_page_try_pays_with_a_key_of_its_own() {
    let shop = Shop::open().await;
    let visit = shop.world.db.visit(&shop.buyer);
    let body = streamed(message("m-1", "halo"));
    // Two tabs at the same moment make one key.
    let relay = &shop.world.relay;
    let (first, second) = tokio::join!(relay.playground(&visit, bytes(&body)), relay.playground(&visit, bytes(&body)));
    for answer in [first, second] {
        assert!(answer.headers().contains_key("request-id"));
        assert!(
            !answer.headers().keys().any(|name| name.as_str().starts_with("access-control-")),
            "it is a page of ours"
        );
        let (status, text) = text(answer).await;
        assert_eq!(status, 200, "{text}");
        let (name, receipt) = events(&text).pop().unwrap();
        assert_eq!((name.as_str(), receipt["cost_idr_micro"].as_i64()), ("blance_receipt", Some(30_000_000)));
        assert!(receipt["balance_idr_micro"].is_i64(), "the customer is signed in");
    }
    let row = "SELECT count(*) || '|' || min(name) || '|' || min(cap) || '|' || min(cap_period) FROM api_keys WHERE kind = 'playground'";
    let cap = shop.world.db.store.settings().playground.cap_idr * 1_000_000;
    assert_eq!(shop.world.db.one::<String>(row).await, format!("1|Playground|{cap}|month"));

    // A page that hears 401 would sign the customer out. What the provider says about our key is not his matter (PAR-102).
    shop.maker.next(Answer::error(ApiError::bad_key()));
    let (status, told) = text(relay.playground(&visit, bytes(&body)).await).await;
    assert_eq!(status, 403, "{told}");
    // Programs have the API for these.
    let picture = json!([{"type": "image_url", "image_url": {"url": "https://x.example/a.png"}}]);
    let mut with_picture = message("m-1", "x");
    with_picture["messages"][0]["content"] = picture;
    let mut with_tool = message("m-1", "x");
    with_tool["tools"] = json!([{"type": "function", "function": {"name": "a", "parameters": {}}}]);
    for (body, status) in
        [(with_picture, 400), (with_tool, 400), (message("m-1", &"x".repeat(300_000)), 413), (json!({}), 400)]
    {
        let (got, text) = text(relay.playground(&visit, bytes(&body)).await).await;
        assert_eq!(got, status, "{text}");
    }
    assert_eq!(shop.maker.paid_calls(), 2);
    // The rules of the door count here too.
    shop.world.db.sql("UPDATE providers SET countries = '[\"SG\"]'").await;
    let (status, text) = text(relay.playground(&visit, bytes(&body)).await).await;
    assert_eq!(status, 403, "{text}");
    shop.world.is_clean().await;
}

/// PAR-098: any model for conversations, also one whose maker speaks nothing but OpenAI's chat format.
#[tokio::test]
async fn par_098_the_page_try_reaches_a_model_that_only_knows_chat() {
    let shop = Shop::openai().await;
    shop.world.db.sql("UPDATE providers SET options = '{\"endpoints\":[\"chat\"]}'").await;
    let visit = shop.world.db.visit(&shop.buyer);
    let (status, text) =
        text(shop.world.relay.playground(&visit, bytes(&streamed(message("m-1", "halo")))).await).await;
    assert_eq!(status, 200, "{text}");
    assert_eq!(events(&text).pop().unwrap().0, "blance_receipt");
}

#[tokio::test]
async fn par_099_whoever_leaves_the_page_try_in_the_middle_pays_for_the_thinking_too() {
    let shop = Shop::open().await;
    let visit = shop.world.db.visit(&shop.buyer);
    let gate = Gate::new();
    shop.maker.next(Answer::text(&"satu ".repeat(50)).think(500).gate_after(20, &gate));
    let mut body = streamed(message("m-1", "halo"));
    body["max_tokens"] = json!(5_000);
    let mut answer = shop.world.relay.playground(&visit, bytes(&body)).await;
    let id = answer.headers()["request-id"].to_str().unwrap().parse().unwrap();
    gate.reached().await;
    answer.body_mut().frame().await.unwrap().unwrap();
    drop(answer);
    let row = shop.world.row(id).await;
    assert_eq!((row.state.as_str(), row.input, row.estimated), ("left", 25, true), "{row:?}");
    assert!((500..550).contains(&row.output), "{row:?}");
    shop.world.is_clean().await;
}

#[tokio::test]
async fn a_linked_telegram_user_pays_with_the_key_of_the_link() {
    let shop = Shop::open().await;
    let key = shop
        .world
        .db
        .key_with(&shop.buyer, |key| (key.kind, key.cap) = (blance_shapes::KeyKind::Telegram, RP(5_000)))
        .await;
    let link: Id<Tgl> = Id::random();
    let (user, row) = (shop.buyer.user, key.row);
    shop.world
        .db
        .write(move |tx| {
            let sql = "INSERT INTO telegram_links (public_id, user_id, telegram_user_id, api_key_id, country, state, created_at,
                                                   linked_at)
                       VALUES (?1, ?2, 5, ?3, 'ID', 'linked', ?4, ?4)";
            tx.execute(sql, (link, user, row, tx.now()))?;
            Ok(())
        })
        .await;
    let relay = &shop.world.relay;
    let (status, told) = text(relay.for_telegram(link, bytes(&message("m-1", "halo"))).await).await;
    assert_eq!(status, 200, "{told}");
    assert_eq!(shop.world.db.one::<String>("SELECT client FROM requests").await, "blance-bot");
    let spent = format!("SELECT spent FROM api_keys WHERE id = {}", row.0);
    assert_eq!(shop.world.db.one::<blance_money::Micros>(spent).await, RP(30));
    // A picture may come along, but no address to fetch and no tools.
    let asking = |content: Value| {
        let mut body = message("m-1", "x");
        body["messages"][0]["content"] = json!([content, {"type": "text", "text": "apa ini?"}]);
        bytes(&body)
    };
    let inline =
        json!({"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": "iVBORw0KGgo="}});
    let (status, told) = text(relay.for_telegram(link, asking(inline)).await).await;
    assert_eq!(status, 200, "{told}");
    let fetched = json!({"type": "image", "source": {"type": "url", "url": "https://x.example/a.png"}});
    assert_eq!(text(relay.for_telegram(link, asking(fetched)).await).await.0, 400);
    let mut with_tool = message("m-1", "x");
    with_tool["tools"] = json!([{"name": "a", "input_schema": {}}]);
    assert_eq!(text(relay.for_telegram(link, bytes(&with_tool)).await).await.0, 400);
    // After 90 days nobody knows the country any more, and the provider wants to know it.
    shop.world.db.sql("UPDATE providers SET countries = '[\"ID\"]'").await;
    assert_eq!(text(relay.for_telegram(link, bytes(&message("m-1", "halo"))).await).await.0, 200);
    shop.world.db.later(Duration::from_secs(91 * 86_400));
    assert_eq!(text(relay.for_telegram(link, bytes(&message("m-1", "halo"))).await).await.0, 403);
    // A link that was taken away pays nothing.
    shop.world.db.sql("UPDATE telegram_links SET state = 'ended', ended_at = 5").await;
    assert_eq!(text(relay.for_telegram(link, bytes(&message("m-1", "halo"))).await).await.0, 404);
    assert_eq!(text(relay.for_telegram(Id::random(), bytes(&message("m-1", "halo"))).await).await.0, 404);
}

#[tokio::test]
async fn par_147_an_operator_can_try_a_provider_that_is_still_off() {
    for is_openai in [false, true] {
        let shop = if is_openai { Shop::openai().await } else { Shop::open().await };
        shop.world.db.sql("UPDATE providers SET state = 'off', approval_ref = NULL").await;
        let relay = &shop.world.relay;
        let probe = relay.probe(shop.provider.id, "m-1").await.unwrap();
        assert_eq!((probe.ok, probe.status), (true, Some(200)), "{probe:?}");
        assert!(shop.maker.refused().is_empty(), "{:?}", shop.maker.refused());
        if is_openai {
            // Models that make embeddings are asked for one, and other makers in the format they have.
            shop.world.db.model_with("embed-1", shop.provider, |new| new.embedding = true).await;
            assert!(relay.probe(shop.provider.id, "embed-1").await.unwrap().ok);
            assert_eq!(shop.maker.last().path, "/v1/embeddings");
            shop.world.db.sql("UPDATE providers SET options = '{\"endpoints\": [\"chat\"]}'").await;
            assert!(relay.probe(shop.provider.id, "m-1").await.unwrap().ok);
            assert_eq!(shop.maker.last().path, "/v1/chat/completions");
            let other = Shop::with(MockModel::builder().other_maker().start().await, "openai", "deepseek").await;
            assert!(other.world.relay.probe(other.provider.id, "m-1").await.unwrap().ok);
        }
        shop.maker.next(Answer::error(ApiError::balance_too_low()));
        let probe = relay.probe(shop.provider.id, "m-1").await.unwrap();
        assert!(
            !probe.ok && probe.says.contains("credit balance is too low"),
            "an operator reads the real words: {probe:?}"
        );
        shop.maker.cut_connections();
        shop.maker.refuse_connections(true);
        let probe = relay.probe(shop.provider.id, "m-1").await.unwrap();
        assert!(!probe.ok && probe.status.is_none());
        assert_eq!(shop.world.db.one::<i64>("SELECT count(*) FROM requests").await, 0, "no customer pays for it");
        assert_eq!(relay.probe(blance_common::ProviderId(99), "x").await, Err(AskError::Unknown));
    }
}

#[tokio::test]
async fn par_148_the_catalogue_is_compared_with_the_provider_every_night() {
    let shop = Shop::open().await;
    let names: Vec<String> =
        shop.world.relay.remote_models(shop.provider.id).await.unwrap().into_iter().map(|m| m.id).collect();
    assert!(names.contains(&"claude-opus-5-6".to_owned()) && names.is_sorted(), "{names:?}");
    // The stand-in does not know m-1.
    shop.world.job("model_refresh").await.unwrap();
    shop.world.told_operators("gone:", 1).await;
    shop.maker.refuse_connections(true);
    shop.maker.cut_connections();
    assert!(shop.world.job("model_refresh").await.unwrap_err().starts_with("Maker One: "));

    // A model with a date on which it retires.
    let stand_in = serve(axum::Router::new().route("/v1/models", axum::routing::get(|| async {
        axum::Json(json!({"data": [{"id": "m-1", "display_name": "M One", "max_input_tokens": 200_000, "max_tokens": 64_000,
                                    "retires_at": "2027-05-01T00:00:00Z"}], "has_more": false}))
    })))
    .await;
    let url = stand_in.url();
    let provider = shop.world.db.provider_with("Maker Two", |new| new.base_url = url).await;
    let known = shop.world.relay.remote_models(provider.id).await.unwrap().remove(0);
    assert_eq!(
        (known.name.as_deref(), known.context_tokens, known.max_output),
        (Some("M One"), Some(200_000), Some(64_000))
    );
    shop.world.db.sql(format!("UPDATE routes SET provider_id = {}", provider.id.0)).await;
    shop.world.db.sql(format!("UPDATE providers SET state = 'off' WHERE id = {}", shop.provider.id.0)).await;
    shop.world.job("model_refresh").await.unwrap();
    let day = "SELECT strftime('%Y-%m-%d', retires_at / 1000, 'unixepoch') FROM models";
    assert_eq!(shop.world.db.one::<String>(day).await, "2027-05-01");
}

#[tokio::test]
async fn par_149_a_prepaid_balance_is_read_where_the_maker_has_one() {
    let shop = Shop::open().await;
    assert_eq!(shop.world.relay.remote_balance(shop.provider.id).await, Err(AskError::NoBalance));
    let stand_in = serve(axum::Router::new().route(
        "/user/balance",
        axum::routing::get(async |head: http::HeaderMap| {
            assert_eq!(head["authorization"], "Bearer test-provider-key-0001");
            axum::Json(json!({"is_available": true, "balance_infos": [{"currency": "USD", "total_balance": "110.5"}]}))
        }),
    ))
    .await;
    let url = stand_in.url();
    let provider = shop
        .world
        .db
        .provider_with("Maker Two", |new| (new.base_url, new.preset, new.wire) = (url, "deepseek".to_owned(), "openai"))
        .await;
    let left = shop.world.relay.remote_balance(provider.id).await.unwrap();
    assert_eq!((left.amount.as_str(), left.currency.as_str()), ("110.50", "USD"));
}

#[tokio::test]
async fn relay_5_9_quiet_connections_are_kept_awake_and_the_minute_is_written_down() {
    let shop = Shop::open().await;
    shop.world.db.sql("UPDATE providers SET preset = 'anthropic'").await;
    shop.ask("/v1/messages", &message("m-1", "halo")).await;
    let hellos = || shop.maker.seen().iter().filter(|call| call.path == "/api/hello").count();
    shop.world.job("provider_lines").await.unwrap();
    assert_eq!(hellos(), 0, "it had something to do a moment ago");
    shop.world.db.later(Duration::from_secs(60));
    blance_testkit::eventually(PATIENCE, async || {
        shop.world.job("provider_lines").await.unwrap();
        hellos() == 1
    })
    .await;
    shop.world.job("speed").await.unwrap();
    let names = "SELECT group_concat(name) FROM (SELECT name FROM minutes ORDER BY name)";
    let names = shop.world.db.one::<String>(names).await;
    assert!(names.contains("core_p50_us") && names.contains("first_byte_p95_ms:1"), "{names}");
    // The customer has the answer a moment before the request is written down.
    shop.world.running(0).await;
    let health = shop.world.relay.health();
    assert_eq!((health.in_flight, health.body_bytes), (0, 0));
    assert!(health.speed.own_p50.is_some() && health.providers[0].last_ok.is_some());
    assert_eq!(health.providers[0].profiles, "not set up");
}

#[tokio::test]
async fn money_3_3_a_hold_without_a_request_is_closed_after_a_minute() {
    let shop = Shop::open().await;
    shop.world.db.hold(&shop.key, &shop.model, 100).await;
    shop.world.job("forgotten_holds").await.unwrap();
    assert_eq!(shop.world.db.one::<i64>("SELECT count(*) FROM holds").await, 1, "it is only a moment old");
    shop.world.db.later(Duration::from_secs(61));
    let told = shop.world.job("forgotten_holds").await.unwrap_err();
    assert!(told.contains('1'), "{told}");
    shop.world.is_clean().await;
    assert_eq!(shop.world.db.one::<String>("SELECT state FROM requests").await, "lost");
}
