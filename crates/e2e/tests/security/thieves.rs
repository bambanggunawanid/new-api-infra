//! Somebody who holds a secret that is not theirs: a token of a program, an API key, a cookie (35-security.md 5; accounts.md
//! 16, threats 4 and 6).

use std::time::Duration;

use blance_e2e::Stack;
use blance_testkit::{Answer, Endpoint, eventually};
use http::Method;
use serde_json::json;

use crate::cast::{
    VERIFIER, call, code_for_a_program, fetch_token, http, make_key, make_token, owner_of_everything, question,
};

const RP: i64 = 1_000_000;

#[tokio::test]
async fn security_5_a_stolen_token_spends_no_more_than_its_allowance_and_sees_no_secret() {
    let stack = Stack::start().await;
    let rina = owner_of_everything(&stack, "rina", 77).await;
    let keys = format!("{}/api/v1/keys", stack.site);
    for token in [&rina.token_secret, &rina.device_token] {
        // Whatever can be read holds no key, no other token and no way to one.
        for route in blance_api::account::routes().iter().filter(|route| route.method == Method::GET) {
            if route.path == "/api/v1/live" {
                continue;
            }
            let id = if route.path.contains("keys") { &rina.key } else { &rina.request };
            let told =
                call(Method::GET, &format!("{}{}", stack.site, route.path.replace("{id}", id)), token, None).await;
            assert_eq!(told.status, 200, "{}: {}", route.path, told.text);
            for secret in [&rina.key_secret, &rina.token_secret, &rina.device_token] {
                assert!(!told.text.contains(secret.as_str()), "{}", route.path);
            }
            // Who somebody is stands at one address only.
            assert!(!told.text.contains(&rina.person.buyer.email) || route.path == "/api/v1/me", "{}", route.path);
        }
        // The pages do not know tokens, and neither do the models.
        for path in ["/app", "/app/money", "/app/account", "/app/keys", "/app/live", "/app/account/export.zip"] {
            let status = call(Method::GET, &format!("{}{path}", stack.site), token, None).await.status;
            assert!(status == 303 || status == 401, "{path}: {status}");
        }
        let asked = call(Method::POST, &format!("{}/v1/messages", stack.api), token, Some(&question("Hi"))).await;
        assert_eq!(asked.status, 401);
    }

    // The key of somebody's program can be held back, never opened further.
    let one = format!("{keys}/{}", rina.key);
    let version = |told: &crate::cast::Told| told.json()["version"].as_i64().unwrap();
    let now = version(&call(Method::GET, &one, &rina.token_secret, None).await);
    let raise = json!({"version": now, "cap_idr_micro": 90_000 * RP});
    let told = call(Method::PATCH, &one, &rina.token_secret, Some(&raise)).await;
    assert_eq!((told.status, told.code().as_str()), (403, "confirm_in_browser"));
    let pause = json!({"version": now, "switch": "paused"});
    let paused = call(Method::PATCH, &one, &rina.token_secret, Some(&pause)).await;
    assert_eq!(paused.status, 200, "{}", paused.text);
    let resume = json!({"version": version(&paused), "switch": "working"});
    let told = call(Method::PATCH, &one, &rina.token_secret, Some(&resume)).await;
    assert_eq!((told.status, told.code().as_str()), (403, "confirm_in_browser"));

    // New keys: many at once get no more than the allowance of Rp 75.000 together.
    let new = |cap: i64| json!({"name": "mine", "cap_idr_micro": cap * RP, "cap_period": "month"});
    let told = call(Method::POST, &keys, &rina.token_secret, Some(&new(75_001))).await;
    assert_eq!((told.status, told.code().as_str()), (403, "confirm_in_browser"));
    let body = new(25_000);
    let mut all = tokio::task::JoinSet::new();
    for _ in 0..12 {
        let (keys, token, body) = (keys.clone(), rina.token_secret.clone(), body.clone());
        all.spawn(async move { call(Method::POST, &keys, &token, Some(&body)).await });
    }
    let told = all.join_all().await;
    let made: Vec<_> = told.iter().filter(|told| told.status == 201 || told.status == 200).collect();
    assert_eq!(made.len(), 3, "{told:?}");
    let stolen = made[0].json()["secret"].as_str().unwrap().to_owned();
    stack.outside.model.next(Answer::text("Halo"));
    let ask = format!("{}/v1/messages", stack.api);
    assert_eq!(call(Method::POST, &ask, &stolen, Some(&question("Hi"))).await.status, 200);

    // The owner removes the token on the website: from this moment on it opens nothing, and its keys stand still.
    let mut owner = rina.visitor.clone();
    let remove = format!("/app/account/tokens/{}/remove", rina.token);
    owner.get(&remove).await;
    assert_eq!(owner.send(&remove, &[]).await.status, 303);
    assert_eq!(call(Method::GET, &keys, &rina.token_secret, None).await.status, 401);
    let told = call(Method::POST, &ask, &stolen, Some(&question("Hi"))).await;
    assert_eq!((told.status, told.code().as_str()), (403, "key_paused"));
    assert_eq!(call(Method::GET, &keys, &rina.device_token, None).await.status, 200, "the other program goes on");
}

#[tokio::test]
async fn security_5_an_open_stream_ends_with_the_token_that_opened_it() {
    let stack = Stack::start().await;
    let rina = owner_of_everything(&stack, "rina", 77).await;
    let mut open = Vec::new();
    for token in [&rina.token_secret, &rina.device_token] {
        let request = http().get(format!("{}/api/v1/live", stack.site)).bearer_auth(token);
        let mut answer = request.send().await.unwrap();
        assert_eq!(answer.status(), 200);
        assert!(answer.chunk().await.unwrap().is_some());
        open.push(answer);
    }
    let mut owner = rina.visitor.clone();
    for (kind, id) in [("tokens", &rina.token), ("devices", &rina.device)] {
        let remove = format!("/app/account/{kind}/{id}/remove");
        owner.get(&remove).await;
        assert_eq!(owner.send(&remove, &[]).await.status, 303);
    }
    for mut answer in open {
        let the_end = async { while let Ok(Some(_)) = answer.chunk().await {} };
        tokio::time::timeout(Duration::from_secs(5), the_end).await.expect("the stream goes on without its token");
    }
}

#[tokio::test]
async fn security_5_a_stolen_key_tells_neither_the_balance_nor_the_name_of_its_owner() {
    let stack = Stack::start().await;
    let rina = stack.customer_with_credit("rina", 43_210).await;
    let mut visitor = stack.visitor();
    visitor.sign_in(&rina).await;
    let (_, key) = make_key(&mut visitor, "rina-only", "1000000").await;
    let models = call(Method::GET, &format!("{}/v1/models", stack.api), &key, None).await;
    let receipt = http().post(format!("{}/v1/messages", stack.api)).bearer_auth(&key).header("x-blance-receipt", "1");
    let small = question("Hi").to_string();
    let receipt = receipt.header("content-type", "application/json").body(small).send().await.unwrap();
    assert_eq!(receipt.status(), 200);
    let headers = format!("{:?}", receipt.headers());
    let receipt = receipt.text().await.unwrap();
    assert!(headers.contains("x-blance-cost") || receipt.contains("cost"), "there is no receipt: {headers} {receipt}");
    // Too little for this one: the holder of the key hears what the request could cost, and no more.
    // This is why the provider counts it before anything is said.
    stack.outside.model.next_for(Endpoint::CountTokens, Answer::count(90_000));
    let long =
        json!({"model": "small-1", "max_tokens": 50, "messages": [{"role": "user", "content": "x".repeat(400_000)}]});
    let refused = call(Method::POST, &format!("{}/v1/messages", stack.api), &key, Some(&long)).await;
    assert_eq!((refused.status, refused.code().as_str()), (402, "credit_balance_exhausted"), "{}", refused.text);
    for said in [&models.text, &receipt, &headers, &refused.text] {
        let left = stack.db.one::<i64>("SELECT balance FROM wallets").await;
        let left = [left.to_string(), (left / RP).to_string(), "43210".into(), "43.210".into(), "43.1".into()];
        for word in left.iter().map(String::as_str).chain(["rina", "usr_", "example.com"]) {
            assert!(!said.contains(word), "{word} in {said}");
        }
    }
}

#[tokio::test]
async fn e03_a_copied_cookie_ends_the_session_and_the_owner_hears_of_it() {
    let stack = Stack::start().await;
    let rina = stack.customer("rina").await;
    let mut browser = stack.visitor();
    browser.sign_in(&rina).await;
    let mut thief = browser.clone();
    thief.headers.push(("x-test-ip", "203.0.113.66".to_owned()));
    // A quarter of an hour after the sign-in a whole key and a change of who can get in need the password.
    let (key, _) = make_key(&mut browser, "mine", "25000").await;
    stack.advance(Duration::from_secs(16 * 60)).await;
    assert_eq!(thief.get("/app/keys").await.status, 200, "the copy works until the browser gets a new secret");
    let asked = thief.get(&format!("/app/keys/{key}")).await;
    assert_eq!(asked.status, 200);
    let shown = thief.send(&format!("/app/keys/{key}/reveal"), &[]).await;
    assert_eq!((shown.status, shown.body.contains("sk-blc-") && shown.count("#secret-text") == 1), (422, false));
    for (path, fields) in [
        ("/app/account/password", vec![("password", "ganti sandi orang lain 1")]),
        ("/app/account/email", vec![("email", "thief@example.org")]),
        ("/app/account/tokens", vec![("name", "x")]),
    ] {
        thief.get(path).await;
        let got = thief.send(path, &fields).await;
        assert!(
            got.status == 422 || got.header("location").starts_with("/confirm"),
            "{path}: {} {}",
            got.status,
            got.words()
        );
    }
    assert_eq!(stack.db.one::<i64>("SELECT count(*) FROM personal_tokens").await, 0);
    // After half a day it is not enough to be signed in for anything that lets more be spent.
    stack.advance(Duration::from_secs(12 * 3600)).await;
    let count = "SELECT count(*) || ' ' || sum(cap) FROM api_keys";
    let before = stack.db.one::<String>(count).await;
    thief.get("/app/keys/new").await;
    thief.send("/app/keys/new", &[("name", "more"), ("cap", "900000")]).await;
    let raise = format!("/app/keys/{key}/raise");
    thief.get(&raise).await;
    thief.send(&raise, &[("cap", "own"), ("own", "900000")]).await;
    assert_eq!(stack.db.one::<String>(count).await, before);
    // The next day the browser of the owner takes a new secret; the copy that comes with the old one is found out.
    stack.advance(Duration::from_secs(24 * 3600)).await;
    browser.get("/app/keys").await;
    assert_eq!(browser.get("/app/keys").await.status, 200);
    stack.advance(Duration::from_secs(61)).await;
    let mut copy = stack.visitor();
    copy.headers.push(("x-test-ip", "203.0.113.66".to_owned()));
    copy.cookies.extend(thief.cookies.clone());
    let old = copy.get("/app/keys").await;
    // The thief may have been the one who took the new secret first. Then the owner is the one who comes with the old one:
    // either way the session is over for both.
    let own = browser.get("/app/keys").await;
    assert!(old.status == 303 && own.status == 303, "{} {}", old.status, own.status);
    eventually(Duration::from_secs(20), || async {
        let mails = stack.outside.mail.mails_to(&rina.buyer.email);
        mails.iter().any(|mail| mail.text().contains("203.0.113.66"))
    })
    .await;
}

#[tokio::test]
async fn security_5_a_code_that_two_programs_have_lets_neither_of_them_in() {
    let stack = Stack::start().await;
    let rina = stack.customer("rina").await;
    let mut visitor = stack.visitor();
    visitor.sign_in(&rina).await;
    let me = format!("{}/api/v1/me", stack.site);
    let error = |told: &crate::cast::Told| told.json()["error"].as_str().unwrap_or_default().to_owned();

    // Somebody has read the code on its way back and does not know the secret behind it. Then it is worth nothing any more.
    let code = code_for_a_program(&mut visitor, "laptop").await;
    let other = VERIFIER.replace('d', "e");
    let told = fetch_token(&stack, &code, &other).await;
    assert_eq!((told.status, error(&told).as_str()), (400, "invalid_grant"), "{}", told.text);
    let told = fetch_token(&stack, &code, VERIFIER).await;
    assert_eq!((told.status, error(&told).as_str()), (400, "invalid_grant"), "{}", told.text);

    // Somebody has the secret as well: whoever comes second gets nothing, and what the first one got ends.
    let code = code_for_a_program(&mut visitor, "laptop").await;
    let first = fetch_token(&stack, &code, VERIFIER).await.json()["access_token"].as_str().unwrap().to_owned();
    assert_eq!(call(Method::GET, &me, &first, None).await.status, 200);
    let told = fetch_token(&stack, &code, VERIFIER).await;
    assert_eq!((told.status, error(&told).as_str()), (400, "invalid_grant"), "{}", told.text);
    assert_eq!(call(Method::GET, &me, &first, None).await.status, 401);

    // A code that nobody fetches is over after a while.
    let code = code_for_a_program(&mut visitor, "laptop").await;
    stack.advance(Duration::from_secs(11 * 60)).await;
    assert_eq!(fetch_token(&stack, &code, VERIFIER).await.status, 400);
}

#[tokio::test]
async fn security_5_whoever_guesses_tokens_waits_and_the_right_one_is_served() {
    let stack = Stack::start().await;
    let rina = stack.customer("rina").await;
    let mut visitor = stack.visitor();
    visitor.sign_in(&rina).await;
    let token = make_token(&mut visitor, "report", "10.000").await;
    // Somebody tries tokens. The right one is served all the same, from the same place.
    let me = format!("{}/api/v1/me", stack.site);
    let mut slowed = 0;
    for number in 0..90 {
        let told = call(Method::GET, &me, &format!("blc_pt_{number:043}"), None).await;
        assert!(told.status == 401 || told.status == 429, "{}", told.text);
        slowed += u32::from(told.status == 429);
    }
    assert!(slowed >= 25, "{slowed}");
    assert_eq!(call(Method::GET, &me, &token, None).await.status, 200);
}
