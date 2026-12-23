use std::time::Duration;

use blance_testkit::{Fault, Gate, MockBreachList, MockTurnstile, eventually, plain_client};
use serde_json::{Value, json};
use sha1::{Digest as _, Sha1};

use crate::SOON;

async fn check(turnstile: &MockTurnstile, fields: Value) -> Value {
    let url = format!("{}/turnstile/v0/siteverify", turnstile.url());
    let form: Vec<(String, String)> = fields
        .as_object()
        .unwrap()
        .iter()
        .map(|(key, value)| (key.clone(), value.as_str().unwrap().to_owned()))
        .collect();
    let by_form: Value = plain_client().post(url).form(&form).send().await.unwrap().json().await.unwrap();
    by_form
}

#[tokio::test]
async fn a_token_works_once_for_its_action_and_host() {
    let turnstile = MockTurnstile::start().await;
    let (secret, token) = (turnstile.secret(), turnstile.token("signup"));
    let ask = json!({"secret": secret, "response": token, "remoteip": "127.0.0.1", "idempotency_key": "k1"});
    let first = check(&turnstile, ask.clone()).await;
    assert_eq!(
        (&first["success"], &first["action"], &first["hostname"]),
        (&json!(true), &json!("signup"), &json!("localhost"))
    );
    // The same check again with its key, as after a lost answer.
    assert_eq!(check(&turnstile, ask).await["success"], true);
    let second = check(&turnstile, json!({"secret": secret, "response": token, "idempotency_key": "k2"})).await;
    assert_eq!(second["error-codes"], json!(["timeout-or-duplicate"]));
    let without = turnstile.token("login");
    assert_eq!(check(&turnstile, json!({"secret": secret, "response": without})).await["success"], true);
    assert_eq!(check(&turnstile, json!({"secret": secret, "response": without})).await["success"], false);
}

#[tokio::test]
async fn wrong_tokens_and_secrets_get_the_documented_codes() {
    let turnstile = MockTurnstile::start().await;
    let secret = turnstile.secret();
    let old = turnstile.token("login");
    turnstile.expire(&old);
    for (ask, code) in [
        (json!({}), "missing-input-secret"),
        (json!({"secret": "x", "response": "y"}), "invalid-input-secret"),
        (json!({"secret": secret}), "missing-input-response"),
        (json!({"secret": secret, "response": "y"}), "invalid-input-response"),
        (json!({"secret": secret, "response": old}), "timeout-or-duplicate"),
    ] {
        let answer = check(&turnstile, ask).await;
        assert_eq!((&answer["success"], &answer["error-codes"]), (&json!(false), &json!([code])));
    }
    let foreign = turnstile.token_for("login", "evil.example");
    let answer = check(&turnstile, json!({"secret": secret, "response": foreign})).await;
    assert_eq!((&answer["success"], &answer["hostname"]), (&json!(true), &json!("evil.example")));
}

fn halves(password: &str) -> (String, String) {
    let hash = data_encoding::HEXUPPER.encode(&Sha1::digest(password));
    (hash[..5].to_owned(), hash[5..].to_owned())
}

#[tokio::test]
async fn the_breach_list_answers_by_the_first_five_characters() {
    let breach = MockBreachList::start().await;
    breach.leak("kucing-hitam-2024", 7);
    let ask = async |start: &str, padding: &str| {
        let url = format!("{}/range/{start}", breach.url());
        let answer = plain_client().get(url).header("add-padding", padding).send().await.unwrap();
        (answer.status().as_u16(), answer.text().await.unwrap())
    };
    let (start, rest) = halves("kucing-hitam-2024");
    let (status, text) = ask(&start, "false").await;
    assert_eq!(status, 200);
    assert!(text.lines().any(|line| line == format!("{rest}:7")));
    let (_, padded) = ask(&start.to_lowercase(), "true").await;
    assert!(padded.lines().count() >= 800 && padded.contains(&format!("{rest}:7")));
    assert!(padded.lines().filter(|line| line.ends_with(":0")).count() > 700);
    assert!(padded.lines().all(|line| line.split(':').next().unwrap().len() == 35));
    let (start, rest) = halves("a password nobody has");
    assert!(!ask(&start, "true").await.1.contains(&rest));
    assert_eq!(ask("12", "true").await.0, 400);
    assert_eq!(ask("GGGGG", "true").await.0, 400);
    // The widely published first line of this list.
    let (start, rest) = halves("password");
    assert_eq!((start.as_str(), rest.as_str()), ("5BAA6", "1E4C9B93F3F0682250B6CF8331B7EE68FD8"));
}

#[tokio::test]
async fn every_fault_of_a_small_service_happens_as_ordered() {
    let breach = MockBreachList::start().await;
    let url = format!("{}/range/5BAA6", breach.url());
    let client = plain_client();
    let ask = || client.get(&url).send();
    let gate = Gate::new();
    breach.fault(Fault::Status(503, "busy".to_owned()));
    breach.fault(Fault::Page);
    breach.fault(Fault::Redirect("http://example.test/".to_owned()));
    breach.fault(Fault::Close);
    breach.fault(Fault::LoseAnswer);
    breach.fault(Fault::CutShort);
    breach.fault(Fault::Slow(Duration::from_millis(30)));
    breach.fault(Fault::Hold(gate.clone()));

    let answer = ask().await.unwrap();
    assert_eq!((answer.status().as_u16(), answer.text().await.unwrap().as_str()), (503, "busy"));
    let answer = ask().await.unwrap();
    assert!(answer.status() == 200 && answer.text().await.unwrap().starts_with("<!DOCTYPE html>"));
    let answer = ask().await.unwrap();
    assert_eq!(
        (answer.status().as_u16(), answer.headers()["location"].to_str().unwrap()),
        (302, "http://example.test/")
    );
    assert!(ask().await.is_err());
    assert!(ask().await.is_err());
    let answer = ask().await.unwrap();
    assert!(answer.status() == 200 && answer.text().await.is_err());
    let start = tokio::time::Instant::now();
    assert_eq!(ask().await.unwrap().status(), 200);
    assert!(start.elapsed() >= Duration::from_millis(30));
    let held = tokio::spawn(ask());
    gate.reached().await;
    assert!(!held.is_finished());
    gate.open();
    assert_eq!(held.await.unwrap().unwrap().status(), 200);

    breach.always(Fault::Hang);
    let limit = Duration::from_millis(50);
    assert!(tokio::time::timeout(limit, ask()).await.is_err());
    assert!(tokio::time::timeout(limit, ask()).await.is_err());
    breach.heal();
    eventually(SOON, async || ask().await.is_ok_and(|answer| answer.status() == 200)).await;
}
