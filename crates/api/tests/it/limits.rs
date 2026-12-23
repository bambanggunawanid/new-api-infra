//! How often and how much.

use std::time::Duration;

use blance_shapes::{Code, Scope};
use reqwest::Method;
use serde_json::json;

use crate::world::{Reply, World};

#[tokio::test]
async fn new_keys_are_counted_for_the_account_and_reading_goes_on() {
    let world = World::new().await;
    let budi = world.buyer("budi").await;
    let one = world.token(&budi, &Scope::ALL, 1).await;
    let two = world.token(&budi, &Scope::ALL, 1).await;
    for n in 0..20 {
        let token = if n % 2 == 0 { &one } else { &two };
        world.send(token, Method::POST, "/api/v1/keys", &json!({"name": "ci"})).await.is(Code::CapRequired);
    }
    let full = world.send(&one, Method::POST, "/api/v1/keys", &json!({"name": "ci"})).await;
    full.is(Code::RateLimited);
    assert_eq!((full.header("retry-after"), full.message().as_str()), ("60", "Too many calls in a short time."));
    assert_eq!(world.ask(&two, Method::GET, "/api/v1/keys").await.status, 200);
    let dewi = world.buyer("dewi").await;
    let other = world.token(&dewi, &Scope::ALL, 1).await;
    world.send(&other, Method::POST, "/api/v1/keys", &json!({"name": "ci"})).await.is(Code::CapRequired);
    world.db.later(Duration::from_secs(60));
    world.send(&one, Method::POST, "/api/v1/keys", &json!({"name": "ci"})).await.is(Code::CapRequired);
}

#[tokio::test]
async fn somebody_who_guesses_tokens_waits_and_the_right_token_beside_them_does_not() {
    let world = World::new().await;
    let budi = world.buyer("budi").await;
    let token = world.token(&budi, &[Scope::AccountRead], 0).await;
    world.set("limits.bad_keys_per_minute", json!(3)).await;
    for _ in 0..3 {
        world.ask("blc_pt_wrong", Method::GET, "/api/v1/me").await.is(Code::TokenInvalid);
    }
    let full = world.ask("blc_pt_wrong", Method::GET, "/api/v1/me").await;
    full.is(Code::RateLimited);
    assert_eq!(full.header("retry-after"), "60");
    assert_eq!(world.ask(&token, Method::GET, "/api/v1/me").await.status, 200);
    let elsewhere = world.call(Method::GET, "/api/v1/me").header("x-real-ip", "198.51.100.1");
    let elsewhere = Reply::of(elsewhere).await;
    elsewhere.is(Code::TokenInvalid);
    assert_eq!(elsewhere.message(), "No token was sent. Use the header \"Authorization: Bearer blc_pt_…\".");
    let key = Reply::of(world.call(Method::GET, "/api/v1/me").header("x-real-ip", "198.51.100.1").bearer_auth("sk-x"));
    assert_eq!(key.await.message(), "This is an API key. The account API needs a token.");
}

#[tokio::test]
async fn one_network_cannot_keep_the_door_busy() {
    let world = World::new().await;
    // An address that does not exist costs nothing but the counting.
    for _ in 0..24 {
        let calls = (0..50).map(|_| world.http.get(format!("http://{}/api/v1/none", world.outside.addr())).send());
        for reply in futures_util::future::join_all(calls).await {
            assert_eq!(reply.unwrap().status(), 404);
        }
    }
    let full = Reply::of(world.call(Method::GET, "/api/v1/none")).await;
    full.is(Code::RateLimited);
    // The same at the other half of the door, in the words of its RFC.
    let full = world.form("/oauth/token", &[]).await;
    assert_eq!((full.status, full.json()["error"].as_str()), (429, Some("slow_down")));
    assert!(!full.header("retry-after").is_empty());
}

#[tokio::test]
async fn a_body_that_is_too_large_is_not_read_to_its_end() {
    let world = World::new().await;
    let budi = world.buyer("budi").await;
    let token = world.token(&budi, &Scope::ALL, 1).await;
    let large = json!({"name": "x".repeat(70_000)});
    let refused = world.send(&token, Method::POST, "/api/v1/keys", &large).await;
    refused.is(Code::RequestTooLarge);
    assert_eq!(refused.message(), "The request is larger than 64 KB.");
    let refused = world.form("/oauth/token", &[("grant_type", &"x".repeat(20_000))]).await;
    assert_eq!((refused.status, refused.json()["error"].as_str()), (413, Some("invalid_request")));
}
