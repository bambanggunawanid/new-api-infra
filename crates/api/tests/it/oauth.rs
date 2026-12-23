//! Signing in and out as a program does it, in the words of RFC 6749, 7009, 7636 and 8628.

use std::time::Duration;

use blance_accounts::programs::{Allow, TokenForm};
use blance_client::Site;
use blance_client::signin::{Wish, browser, device, sign_out};
use blance_shapes::{CapPeriod, Code, DeviceStart, KeyKind, Scope, TokenAnswer};
use blance_testkit::{Buyer, eventually};
use futures_util::future::join_all;
use reqwest::Method;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

use crate::world::{REDIRECT, RP, Reply, World, typed};

const CODE_GRANT: &str = "urn:ietf:params:oauth:grant-type:device_code";

fn error(reply: &Reply) -> (u16, String) {
    let body = reply.json();
    assert!(!body["error_description"].as_str().unwrap().is_empty() && body.as_object().unwrap().len() == 2, "{body}");
    assert_eq!((reply.header("cache-control"), reply.header("pragma")), ("no-store", "no-cache"));
    (reply.status, body["error"].as_str().unwrap().to_owned())
}

async fn start(world: &World) -> DeviceStart {
    let fields = [("client_id", "blance-cli"), ("scope", "account:read keys:write"), ("device_name", "build-server")];
    let reply = world.form("/oauth/device/code", &fields).await;
    let text = reply.text.clone();
    // names-ok: verification_uri_complete must never be sent, because a link alone is never enough.
    let forbidden = "verification_uri_complete"; // names-ok: see above
    assert!(!text.contains(forbidden), "{text}");
    typed(&reply)
}

async fn poll(world: &World, start: &DeviceStart) -> Reply {
    let fields = [("grant_type", CODE_GRANT), ("client_id", "blance-cli"), ("device_code", &start.device_code)];
    world.form("/oauth/token", &fields).await
}

async fn allow(world: &World, buyer: &Buyer, typed: &str, keys_write: bool) {
    let visit = world.visit(buyer);
    let ask = world.accounts.look_up_code(&visit, typed).await.unwrap();
    assert_eq!(ask.device_name, "build-server");
    let allow = Allow { cap: RP(20_000), period: CapPeriod::Month, keys_write, same_person: true };
    world.accounts.approve_code(&visit, ask.id, allow).await.unwrap();
}

#[tokio::test]
async fn e36_the_command_line_signs_in_with_the_browser_and_out_again() {
    let world = World::new().await;
    let budi = world.buyer("budi").await;
    let http = world.library();
    let site = Site::find(&http, &world.site).await.unwrap();
    let pending = browser::begin(&http, &site, &Wish::everything("budi-laptop")).await.unwrap();
    // The page on the website, and the browser that follows its answer.
    let page = url::Url::parse(&pending.address).unwrap();
    let mut asked = blance_accounts::programs::Authorize::default();
    for (name, value) in page.query_pairs().into_owned() {
        match name.as_str() {
            "client_id" => asked.client_id = value,
            "redirect_uri" => asked.redirect_uri = value,
            "response_type" => asked.response_type = value,
            "code_challenge" => asked.code_challenge = value,
            "code_challenge_method" => asked.code_challenge_method = value,
            "state" => asked.state = value,
            "scope" => asked.scope = value,
            "device_name" => asked.device_name = value,
            other => panic!("{other}"),
        }
    }
    let allow = Allow { cap: RP(50_000), period: CapPeriod::Month, keys_write: true, same_person: true };
    let back = world.accounts.approve_program(&world.visit(&budi), asked, allow).await.unwrap();
    let back = url::Url::parse(back.expose()).unwrap();
    let browser = async {
        let port = back.port().unwrap();
        let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        let line = format!("{}?{}", back.path(), back.query().unwrap());
        let call = format!("GET {line} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n");
        stream.write_all(call.as_bytes()).await.unwrap();
        let _ = stream.read_to_string(&mut String::new()).await;
    };
    let (credential, ()) = tokio::join!(pending.finish(), browser);
    let credential = credential.unwrap();
    let token = credential.token.as_ref().unwrap().expose().clone();
    let key = world.keys(&token).await.remove(0);
    assert_eq!((credential.key_id, key.kind, key.cap_idr_micro), (Some(key.id), KeyKind::Device, RP(50_000)));

    sign_out(&http, &site, &credential).await.unwrap();
    world.ask(&token, Method::GET, "/api/v1/me").await.is(Code::TokenInvalid);
    assert_eq!(world.db.one::<String>("SELECT state FROM api_keys").await, "deleted", "its key goes with it");
    sign_out(&http, &site, &credential).await.unwrap();
}

#[tokio::test]
async fn e36_a_machine_without_a_browser_signs_in_with_a_typed_code() {
    let world = World::new().await;
    let budi = world.buyer("budi").await;
    let begun = start(&world).await;
    assert_eq!((begun.expires_in, begun.interval), (600, 5));
    assert_eq!(begun.verification_uri, format!("{}/device", world.site));
    assert_eq!(error(&poll(&world, &begun).await), (400, "authorization_pending".to_owned()));
    let early = poll(&world, &begun).await;
    assert_eq!(error(&early), (400, "slow_down".to_owned()));
    allow(&world, &budi, &begun.user_code, false).await;
    world.db.later(Duration::from_secs(11));
    let answer: TokenAnswer = typed(&poll(&world, &begun).await);
    assert_eq!((answer.token_type.as_str(), answer.scope.as_str()), ("Bearer", "account:read"));
    assert_eq!(answer.api_base, format!("http://127.0.0.1:{}", world.outside.addr().port()));
    assert!(answer.api_key.starts_with("sk-blc-"));
    let refused = world.send(&answer.access_token, Method::POST, "/api/v1/keys", &serde_json::json!({})).await;
    refused.is(Code::ScopeMissing);
    assert_eq!(refused.message(), "This token does not have the scope keys:write.");
}

#[tokio::test]
async fn the_library_waits_as_long_as_it_is_told_until_somebody_types_the_code() {
    let world = World::new().await;
    let budi = world.buyer("budi").await;
    let http = world.library();
    let site = Site::find(&http, &world.site).await.unwrap();
    let pending = device::begin(&http, &site, &Wish::everything("build-server")).await.unwrap();
    let code = pending.code.clone();
    let (credential, ()) = tokio::join!(pending.finish(), allow(&world, &budi, &code, true));
    let credential = credential.unwrap();
    let me = world.account(credential.token.as_ref().unwrap().expose()).me().await.unwrap();
    assert_eq!((me.id, me.scopes), (budi.id, Scope::ALL.to_vec()));
    assert_eq!(me.device.unwrap().key_id, credential.key_id);
}

#[tokio::test]
async fn clients_7_3_a_code_that_comes_twice_ends_what_it_gave() {
    let world = World::new().await;
    let budi = world.buyer("budi").await;
    let form = world.allowed(&budi, 50_000).await;
    let fields = [
        ("grant_type", form.grant_type.as_str()),
        ("client_id", &form.client_id),
        ("code", &form.code),
        ("code_verifier", &form.code_verifier),
        ("redirect_uri", REDIRECT),
        // RFC 6749 3.2: what the server does not know is passed over.
        ("audience", "x"),
    ];
    let first: TokenAnswer = typed(&world.form("/oauth/token", &fields).await);
    assert_eq!(world.ask(&first.access_token, Method::GET, "/api/v1/me").await.status, 200);
    assert_eq!(error(&world.form("/oauth/token", &fields).await), (400, "invalid_grant".to_owned()));
    world.ask(&first.access_token, Method::GET, "/api/v1/me").await.is(Code::TokenInvalid);
}

#[tokio::test]
async fn every_way_to_be_refused_has_the_name_of_the_rfc() {
    let world = World::new().await;
    let budi = world.buyer("budi").await;
    let cli = ("client_id", "blance-cli");
    let code = ("grant_type", "authorization_code");
    for (fields, status, name) in [
        (vec![], 400, "invalid_request"),
        (vec![code], 400, "invalid_request"),
        (vec![code, cli], 400, "invalid_request"),
        (vec![code, cli, ("code", "a"), ("code", "b")], 400, "invalid_request"),
        (vec![("grant_type", CODE_GRANT), cli], 400, "invalid_request"),
        (vec![("grant_type", "password"), cli], 400, "unsupported_grant_type"),
        (vec![("grant_type", "password"), ("client_id", "other")], 401, "invalid_client"),
        (vec![code, cli, ("code", "a"), ("code_verifier", "b"), ("redirect_uri", REDIRECT)], 400, "invalid_grant"),
    ] {
        assert_eq!(error(&world.form("/oauth/token", &fields).await), (status, name.to_owned()), "{fields:?}");
    }
    for (fields, status, name) in [
        (vec![], 400, "invalid_request"),
        (vec![("client_id", "other")], 401, "invalid_client"),
        (vec![cli, ("scope", "keys:reveal")], 400, "invalid_scope"), // names-ok: it must not exist
    ] {
        assert_eq!(error(&world.form("/oauth/device/code", &fields).await), (status, name.to_owned()), "{fields:?}");
    }
    let denied = start(&world).await;
    let visit = world.visit(&budi);
    let ask = world.accounts.look_up_code(&visit, &denied.user_code).await.unwrap();
    world.accounts.deny_code(&visit, ask.id).await.unwrap();
    assert_eq!(error(&poll(&world, &denied).await), (400, "access_denied".to_owned()));
    let old = start(&world).await;
    world.db.later(Duration::from_secs(601));
    assert_eq!(error(&poll(&world, &old).await), (400, "expired_token".to_owned()));
    // JSON is no form.
    let json = world.call(Method::POST, "/oauth/token").json(&serde_json::json!({"grant_type": "x"}));
    assert_eq!(error(&Reply::of(json).await), (400, "invalid_request".to_owned()));
}

#[tokio::test]
async fn giving_a_token_back_says_yes_also_to_one_that_nobody_knows() {
    let world = World::new().await;
    let budi = world.buyer("budi").await;
    let device = world.device(&budi, 50_000).await;
    let script = world.token(&budi, &[Scope::AccountRead], 0).await;
    for token in ["nothing", &device.access_token, &device.access_token, &script] {
        let reply = world.form("/oauth/revoke", &[("token", token), ("token_type_hint", "access_token")]).await;
        assert_eq!((reply.status, reply.text.as_str()), (200, ""));
    }
    for token in [&device.access_token, &script] {
        world.ask(token, Method::GET, "/api/v1/me").await.is(Code::TokenInvalid);
    }
    assert_eq!(error(&world.form("/oauth/revoke", &[]).await), (400, "invalid_request".to_owned()));
    // An API key is no token of this door: it goes on working.
    let key = world.db.key(&budi).await;
    assert_eq!(world.form("/oauth/revoke", &[("token", key.secret.expose())]).await.status, 200);
    let state = format!("SELECT state FROM api_keys WHERE id = {}", key.row.0);
    eventually(Duration::from_secs(5), async || world.db.one::<String>(state.clone()).await == "active").await;
}

/// The code of a sign-in in the browser, sent as a program sends it.
async fn exchange(world: &World, form: &TokenForm) -> Reply {
    let fields = [
        ("grant_type", form.grant_type.as_str()),
        ("client_id", &form.client_id),
        ("code", &form.code),
        ("code_verifier", &form.code_verifier),
        ("redirect_uri", &form.redirect_uri),
    ];
    world.form("/oauth/token", &fields).await
}

#[tokio::test]
async fn clients_7_3_a_code_from_the_browser_is_used_up_by_the_first_who_shows_it() {
    let world = World::new().await;
    let budi = world.buyer("budi").await;
    let refused = (400, "invalid_grant".to_owned());
    // One thing is wrong: refused, and the code is worth nothing any more.
    let wrong: [fn(&mut TokenForm); 3] = [
        |form| form.code_verifier = "x".to_owned(),
        |form| form.redirect_uri = "http://127.0.0.1:49153/callback".to_owned(),
        |form| form.client_id = "blance-desktop".to_owned(),
    ];
    for spoil in wrong {
        let right = world.allowed(&budi, 1_000).await;
        let mut form = right.clone();
        spoil(&mut form);
        assert_eq!(error(&exchange(&world, &form).await), refused);
        assert_eq!(error(&exchange(&world, &right).await), refused);
    }
    let late = world.allowed(&budi, 1_000).await;
    world.db.later(Duration::from_secs(60));
    assert_eq!(error(&exchange(&world, &late).await), refused);
    // On hold between Allow and the exchange. Later it does not work either.
    let held = world.allowed(&budi, 1_000).await;
    world.db.sql("UPDATE users SET state = 'frozen'").await;
    assert_eq!(exchange(&world, &held).await.status, 400);
    world.db.sql("UPDATE users SET state = 'active'").await;
    assert_eq!(error(&exchange(&world, &held).await), refused);
    // Ten at once: one answer at most, and what it gave has ended.
    let form = world.allowed(&budi, 1_000).await;
    let all = join_all((0..10).map(|_| exchange(&world, &form))).await;
    let good: Vec<&Reply> = all.iter().filter(|reply| reply.status == 200).collect();
    assert_eq!(good.len(), 1);
    world.ask(&typed::<TokenAnswer>(good[0]).access_token, Method::GET, "/api/v1/me").await.is(Code::TokenInvalid);
    let left = "SELECT (SELECT count(*) FROM devices WHERE ended_at IS NULL)
                       + (SELECT count(*) FROM api_keys WHERE state <> 'deleted')";
    assert_eq!(world.db.one::<i64>(left).await, 0);
}

#[tokio::test]
async fn clients_7_3_a_typed_code_belongs_to_one_customer_one_program_and_ten_minutes() {
    let world = World::new().await;
    let (budi, dewi) = (world.buyer("budi").await, world.buyer("dewi").await);
    let agree = Allow { cap: RP(20_000), period: CapPeriod::Month, keys_write: false, same_person: true };
    let begun = start(&world).await;
    let ask = world.accounts.look_up_code(&world.visit(&budi), &begun.user_code).await.unwrap();
    // Somebody else has seen the code too.
    assert!(world.accounts.look_up_code(&world.visit(&dewi), &begun.user_code).await.is_err());
    assert!(world.accounts.approve_code(&world.visit(&dewi), ask.id.clone(), agree).await.is_err());
    world.accounts.approve_code(&world.visit(&budi), ask.id, agree).await.unwrap();
    let other = [("grant_type", CODE_GRANT), ("client_id", "blance-desktop"), ("device_code", &begun.device_code)];
    assert_eq!(error(&world.form("/oauth/token", &other).await), (400, "invalid_grant".to_owned()));
    let all = join_all((0..10).map(|_| poll(&world, &begun))).await;
    let good: Vec<&Reply> = all.iter().filter(|reply| reply.status == 200).collect();
    assert_eq!(good.len(), 1);
    let answer: TokenAnswer = typed(good[0]);
    assert_eq!(answer.scope, "account:read", "without what the customer did not allow");
    world.ask(&answer.access_token, Method::GET, "/api/v1/me").await.is(Code::TokenInvalid);
    // Allowed, but fetched too late. Typed too late.
    let late = start(&world).await;
    allow(&world, &budi, &late.user_code, true).await;
    let untyped = start(&world).await;
    world.db.later(Duration::from_secs(600));
    assert_eq!(error(&poll(&world, &late).await), (400, "expired_token".to_owned()));
    assert!(world.accounts.look_up_code(&world.visit(&budi), &untyped.user_code).await.is_err());
    // At most twenty wait in one network.
    for _ in 0..20 {
        start(&world).await;
    }
    let full = world.form("/oauth/device/code", &[("client_id", "blance-cli")]).await;
    assert_eq!((error(&full), full.header("retry-after")), ((429, "slow_down".to_owned()), "5"));
}
