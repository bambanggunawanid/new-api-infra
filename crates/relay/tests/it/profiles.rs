//! Customers have profiles of their own at a provider, so that a ban there hits one of them and not everybody.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use axum::Json;
use axum::extract::{Query, State};
use axum::http::HeaderMap;
use axum::routing::{get, post};
use blance_testkit::{TestDb, serve};
use serde_json::{Value, json};

use crate::world::{RP, Told, World, message};

/// A provider that keeps profiles of our customers.
#[derive(Default)]
struct Profiles {
    logins: std::sync::Mutex<Vec<String>>,
    made: std::sync::Mutex<Vec<Value>>,
    banned: std::sync::Mutex<Vec<String>>,
}

async fn make(State(state): State<Arc<Profiles>>, headers: HeaderMap, Json(body): Json<Value>) -> Json<Value> {
    state.logins.lock().unwrap().push(headers["authorization"].to_str().unwrap().to_owned());
    let mut made = state.made.lock().unwrap();
    made.push(body);
    Json(json!({"id": format!("uprof_{}", made.len()), "type": "user_profile", "enforcement_status": "unrestricted"}))
}

/// The second page has the banned ones, the first page one that nobody here knows.
async fn list(State(state): State<Arc<Profiles>>, Query(asked): Query<HashMap<String, String>>) -> Json<Value> {
    if asked.get("page").map(String::as_str) != Some("two & last") {
        let stranger = json!({"id": "uprof_9", "enforcement_status": "restricted"});
        return Json(json!({"data": [stranger], "next_page": "two & last"}));
    }
    let banned = state.banned.lock().unwrap().clone();
    let data: Vec<Value> = banned.iter().map(|id| json!({"id": id, "enforcement_status": "banned"})).collect();
    Json(json!({"data": data, "next_page": null}))
}

async fn say(headers: HeaderMap) -> ([(&'static str, String); 1], Json<Value>) {
    let profile = headers.get("anthropic-user-profile-id").map_or("none", |id| id.to_str().unwrap()).to_owned();
    let usage = json!({"input_tokens": 1, "output_tokens": 1});
    let content = json!([{"type": "text", "text": profile}]);
    let body = json!({"id": "msg_1", "type": "message", "role": "assistant", "model": "m", "content": content,
                      "stop_reason": "end_turn", "stop_sequence": null, "usage": usage});
    ([("request-id", "req_1".to_owned())], Json(body))
}

#[tokio::test]
async fn relay_5_8_every_paying_customer_has_a_profile_and_a_ban_hits_only_one() {
    let state = Arc::new(Profiles::default());
    let router = axum::Router::new()
        .route("/v1/messages", post(say))
        .route("/v1/user_profiles", get(list).post(make))
        .with_state(state.clone());
    let stand_in = serve(router).await;
    let db = TestDb::new();
    let (url, options) =
        (stand_in.url(), json!({"profiles": "required", "profile_key": 2, "profile_access": "passthrough"}));
    let provider = db.provider_with("Maker One", |new| (new.base_url, new.options) = (url.clone(), options)).await;
    db.write(move |tx| {
        let sealed = tx.seal(blance_vault::Purpose::Provider, &blance_store::places::provider_key(2, &url)?, b"profile-token")?;
        let sql = "INSERT INTO provider_keys (id, provider_id, secret_enc, shown_last4, created_at) VALUES (2, ?1, ?2, 'oken', 1)";
        tx.execute(sql, (provider.id, sealed))?;
        Ok(())
    })
    .await;
    db.model("m-1", provider).await;
    let mut keys = Vec::new();
    for name in ["ann", "ben"] {
        let buyer = db.customer_with(name, |new| new.credit = RP(100_000)).await;
        keys.push(db.key(&buyer).await);
    }
    // Somebody who never paid gets none.
    db.customer("cat").await;
    let world = World::on(db).await;
    let ask = async |key: usize| {
        Told::read(world.post("/v1/messages", &keys[key], &message("m-1", "halo")).send().await.unwrap()).await
    };
    // Nobody is served before the profile is there.
    let told = ask(0).await;
    assert_eq!((told.status, told.code().as_str(), told.header("retry-after")), (503, "model_unavailable", Some("5")));

    world.job("end_users").await.unwrap();
    assert_eq!(state.made.lock().unwrap().len(), 2);
    let first = state.made.lock().unwrap()[0].clone();
    assert_eq!(
        (first["access_type"].as_str(), first["external_user_details"]["entity_type"].as_str()),
        (Some("passthrough"), Some("individual"))
    );
    let name = first["external_user_details"]["reference_id"].as_str().unwrap().to_owned();
    assert!(name.len() == 32 && !first.to_string().contains("ann"), "no name, no address: {first}");
    assert_eq!(state.logins.lock().unwrap()[0], "Bearer profile-token", "a credential of its own");
    world.job("end_users").await.unwrap();
    assert_eq!(state.made.lock().unwrap().len(), 2, "one profile for each customer, once");
    let texts = [ask(0).await, ask(1).await].map(|told| told.json()["content"][0]["text"].as_str().unwrap().to_owned());
    assert_eq!(texts, ["uprof_1", "uprof_2"]);

    // The provider bans the first one. It is found within 15 minutes.
    state.banned.lock().unwrap().push("uprof_1".to_owned());
    world.job("end_users").await.unwrap();
    assert_eq!(ask(0).await.status, 200, "read every 15 minutes, not every minute");
    world.db.later(Duration::from_secs(15 * 60));
    world.job("end_users").await.unwrap();
    let told = ask(0).await;
    assert_eq!(
        (told.status, told.code().as_str(), told.header("x-should-retry")),
        (503, "model_unavailable", Some("false"))
    );
    assert_eq!(ask(1).await.status, 200, "everybody else goes on");
    assert_eq!(world.db.one::<String>("SELECT state FROM end_users WHERE profile = 'uprof_1'").await, "banned");
    assert_eq!(world.db.one::<String>("SELECT scope FROM switches").await, "customer_provider");
    assert_eq!(world.relay.health().providers[0].profiles, "required");
    // Where they are not required, somebody without a profile is served without one.
    world.db.sql("UPDATE providers SET options = json_set(options, '$.profiles', 'on')").await;
    world.db.sql("DELETE FROM end_users WHERE profile = 'uprof_2'").await;
    assert_eq!(ask(1).await.json()["content"][0]["text"], "none");
    assert_eq!(world.relay.health().providers[0].profiles, "on");
    world.is_clean().await;
}
