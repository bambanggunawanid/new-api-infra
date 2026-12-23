//! Keys through the account API: what a token may do, and what happens when a call comes twice.

use std::time::Duration;

use blance_shapes::{CapPeriod, Code, KeyCreated, KeyState, NewKey, Scope};
use reqwest::Method;
use serde_json::{Value, json};

use crate::world::{RP, Reply, World, typed};

const KEYS: &str = "/api/v1/keys";

async fn ready() -> (World, String) {
    let world = World::new().await;
    let budi = world.buyer("budi").await;
    let token = world.token(&budi, &Scope::ALL, 100_000).await;
    (world, token)
}

fn wish(name: &str, rupiah: i64) -> Value {
    json!({"name": name, "cap_idr_micro": rupiah * 1_000_000})
}

async fn once(world: &World, token: &str, once: &str, body: &Value) -> Reply {
    Reply::of(world.call(Method::POST, KEYS).bearer_auth(token).header("idempotency-key", once).json(body)).await
}

fn path(id: &impl std::fmt::Display) -> String {
    format!("{KEYS}/{id}")
}

#[tokio::test]
async fn a_program_makes_reads_changes_and_deletes_a_key() {
    let (world, token) = ready().await;
    let account = world.account(&token);
    let new = NewKey {
        name: "ci".to_owned(),
        cap_idr_micro: Some(RP(50_000)),
        cap_period: CapPeriod::Month,
        models: None,
        addresses: Some(vec!["203.0.113.0/24".to_owned()]),
        expires_at: None,
    };
    let made = account.create_key(&new).await.unwrap();
    assert!(made.secret.starts_with("sk-blc-") && made.secret.starts_with(&made.key.prefix));
    assert_eq!((made.key.state, made.key.cap_idr_micro), (KeyState::Unused, RP(50_000)));
    assert_eq!(made.key.made_by.as_ref().unwrap().name.as_deref(), Some("deploy"));
    assert_eq!(account.key(made.key.id).await.unwrap(), made.key);
    assert_eq!(world.keys(&token).await, std::slice::from_ref(&made.key));

    let lower = json!({"version": made.key.version, "name": "ci 2", "cap_idr_micro": 20_000_000_000_i64});
    let changed = world.send(&token, Method::PATCH, &path(&made.key.id), &lower).await.json();
    assert_eq!((changed["name"].as_str(), changed["cap_idr_micro"].as_i64()), (Some("ci 2"), Some(20_000_000_000)));
    // The same change again was made for the old version.
    let late = world.send(&token, Method::PATCH, &path(&made.key.id), &lower).await;
    late.is(Code::VersionConflict);

    let gone = world.ask(&token, Method::DELETE, &path(&made.key.id)).await;
    assert_eq!((gone.status, gone.text.as_str()), (204, ""));
    world.ask(&token, Method::DELETE, &path(&made.key.id)).await.is(Code::NotFound);
    world.ask(&token, Method::GET, &path(&made.key.id)).await.is(Code::NotFound);
    assert!(world.keys(&token).await.is_empty());
}

#[tokio::test]
async fn accounts_16_the_same_idempotency_key_never_makes_a_second_key() {
    let (world, token) = ready().await;
    let body = wish("ci", 10_000);
    // A client whose answer was lost asks again at once.
    let (a, b) = tokio::join!(once(&world, &token, "abc", &body), once(&world, &token, "abc", &body));
    assert_eq!((a.status, b.status), (201, 201), "{a:?} {b:?}");
    let (a, b): (KeyCreated, KeyCreated) = (typed(&a), typed(&b));
    assert_eq!((a.key.id, &a.secret), (b.key.id, &b.secret));
    once(&world, &token, "abc", &wish("other", 10_000)).await.is(Code::IdempotencyConflict);
    assert_eq!(world.keys(&token).await.len(), 1);

    // After ten minutes the secret stays hidden, and the answer says where the key is.
    world.db.later(Duration::from_secs(601));
    let late = once(&world, &token, "abc", &body).await;
    late.is(Code::AlreadyCreated);
    assert!(!late.text.contains(&a.secret));
    let page = format!("{}/app/keys/{}", world.site, a.key.id);
    assert_eq!(late.json()["error"]["details"]["url"], page.as_str());

    once(&world, &token, &"x".repeat(201), &body).await.is(Code::InvalidRequest);
    let strange =
        world.call(Method::POST, KEYS).bearer_auth(&token).header("idempotency-key", b"\xe9".as_slice()).json(&body);
    let strange = Reply::of(strange).await;
    strange.is(Code::InvalidRequest);
    assert_eq!(strange.param(), "Idempotency-Key");
}

#[tokio::test]
async fn security_5_a_token_never_lets_more_be_spent_than_its_allowance() {
    let (world, token) = ready().await;
    let first: KeyCreated = typed(&world.send(&token, Method::POST, KEYS, &wish("one", 60_000)).await);
    let more = world.send(&token, Method::POST, KEYS, &wish("two", 60_000)).await;
    more.is(Code::ConfirmInBrowser);
    assert_eq!(more.json()["error"]["details"]["url"], format!("{}/app/keys/new", world.site).as_str());
    let second: KeyCreated = typed(&world.send(&token, Method::POST, KEYS, &wish("two", 40_000)).await);
    let raise = json!({"version": second.key.version, "cap_idr_micro": 40_000_000_001_i64});
    let raise = world.send(&token, Method::PATCH, &path(&second.key.id), &raise).await;
    raise.is(Code::ConfirmInBrowser);
    assert_eq!(raise.param(), "cap_idr_micro");
    assert_eq!(raise.json()["error"]["details"]["url"], format!("{}/app/keys/{}", world.site, second.key.id).as_str());
    assert_eq!(world.keys(&token).await.len(), 2);
    assert_eq!(first.key.cap_period, CapPeriod::Total);
}

#[tokio::test]
async fn security_5_a_key_that_the_token_did_not_make_can_only_be_held_back() {
    let (world, token) = ready().await;
    let other = typed::<KeyCreated>(&world.send(&token, Method::POST, KEYS, &wish("site", 50_000)).await).key;
    // As if it had been made on the website.
    world.db.sql("UPDATE api_keys SET token_id = NULL").await;
    let send = async |change: Value| world.send(&token, Method::PATCH, &path(&other.id), &change).await;
    // Without a version: stopping must never fail.
    let paused = send(json!({"switch": "paused"})).await.json();
    assert_eq!(paused["state"], "paused");
    let version = paused["version"].as_i64().unwrap();
    for (change, field) in [
        (json!({"version": version, "switch": "working"}), "switch"),
        (json!({"version": version, "cap_idr_micro": 50_001_000_000_i64}), "cap_idr_micro"),
        (json!({"version": version, "cap_period": "day"}), "cap_period"),
    ] {
        let refused = send(change).await;
        refused.is(Code::ConfirmInBrowser);
        assert_eq!(refused.param(), field);
    }
    let fewer = send(json!({"version": version, "addresses": ["203.0.113.7"], "expires_at": "2099-01-01T00:00:00Z",
                            "cap_idr_micro": 1_000_000_000}));
    let fewer = fewer.await.json();
    assert_eq!(fewer["addresses"], json!(["203.0.113.7/32"]), "{fewer}");
    let version = fewer["version"].as_i64().unwrap();
    for field in ["addresses", "expires_at"] {
        let refused = send(json!({"version": version, field: null})).await;
        refused.is(Code::ConfirmInBrowser);
        assert_eq!(refused.param(), field);
    }
    assert_eq!(world.ask(&token, Method::DELETE, &path(&other.id)).await.status, 204);
}

#[tokio::test]
async fn a_misspelt_field_is_refused_and_never_ignored() {
    let (world, token) = ready().await;
    for (body, code, field) in [
        (json!({"name": "ci"}), Code::CapRequired, ""),
        (json!({"name": "ci", "cap_idr_micro": null}), Code::CapRequired, ""),
        (json!({"cap_idr_micro": 1_000_000}), Code::InvalidRequest, "name"),
        (json!({"name": "ci", "cap_idr_micro": 0}), Code::InvalidRequest, "cap_idr_micro"),
        (json!({"name": "ci", "cap_idr_micro": "50000"}), Code::InvalidRequest, "cap_idr_micro"),
        (json!({"name": "ci", "cap_idr_micro": 1.5}), Code::InvalidRequest, "cap_idr_micro"),
        (json!({"name": "ci", "cap_idr": 50_000}), Code::InvalidRequest, "cap_idr"),
        (json!({"name": "ci", "cap_idr_micro": 1_000_000, "model": "a"}), Code::InvalidRequest, "model"),
        (json!({"name": "ci", "cap_idr_micro": 1_000_000, "models": ["none"]}), Code::InvalidRequest, "models"),
        (json!({"name": "ci", "cap_idr_micro": 1_000_000, "addresses": ["x"]}), Code::InvalidRequest, "addresses"),
        (json!({"name": "ci", "cap_idr_micro": 1_000_000, "cap_period": "year"}), Code::InvalidRequest, "cap_period"),
        (
            json!({"name": "ci", "cap_idr_micro": 1_000_000, "expires_at": "2020-01-01T00:00:00Z"}),
            Code::InvalidRequest,
            "expires_at",
        ),
        (json!(["ci"]), Code::InvalidRequest, ""),
    ] {
        let reply = world.send(&token, Method::POST, KEYS, &body).await;
        reply.is(code);
        assert_eq!(reply.param(), field, "{body}");
    }
    assert!(world.keys(&token).await.is_empty());
    let key = typed::<KeyCreated>(&world.send(&token, Method::POST, KEYS, &wish("ci", 1_000)).await).key;
    let nameless = world.send(&token, Method::PATCH, &path(&key.id), &json!({"name": "x"})).await;
    nameless.is(Code::InvalidRequest);
    assert_eq!(nameless.param(), "version");
    let broken = Reply::of(world.call(Method::POST, KEYS).bearer_auth(&token).body("{")).await;
    broken.is(Code::InvalidRequest);
}

#[tokio::test]
async fn a_key_that_we_have_stopped_is_not_resumed_by_a_program() {
    let (world, token) = ready().await;
    let key = typed::<KeyCreated>(&world.send(&token, Method::POST, KEYS, &wish("ci", 1_000)).await).key;
    world.db.sql("UPDATE api_keys SET state = 'blocked', state_by = 'operator'").await;
    let resume = json!({"version": key.version, "switch": "working"});
    let refused = world.send(&token, Method::PATCH, &path(&key.id), &resume).await;
    refused.is(Code::KeyBlocked);
    assert_eq!(world.keys(&token).await[0].state, KeyState::Blocked);
}
