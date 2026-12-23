//! Every kind of token at every door (E30). The tables are the same ones that the routers are made from.

use blance_api::{Need, Route, account, bot, oauth};
use blance_common::{Id, Key, Req, random_base62};
use blance_shapes::{Code, Scope};
use blance_testkit::Buyer;
use reqwest::{Method, RequestBuilder};
use std::time::Duration;

use crate::world::{BOT, RP, Reply, World};

/// Something that a caller shows, and what it opens.
struct Shown {
    what: &'static str,
    headers: Vec<(&'static str, String)>,
    scopes: Vec<Scope>,
    is_bot: bool,
}

impl Shown {
    fn new(what: &'static str, header: &'static str, value: String) -> Self {
        Self { what, headers: vec![(header, value)], scopes: Vec::new(), is_bot: false }
    }

    fn nothing_for(what: &'static str, token: &str) -> Self {
        Self::new(what, "authorization", format!("Bearer {token}"))
    }

    fn token(what: &'static str, token: &str, scopes: &[Scope]) -> Self {
        Self { scopes: scopes.to_vec(), ..Self::nothing_for(what, token) }
    }

    fn on(&self, mut call: RequestBuilder) -> RequestBuilder {
        for (name, value) in &self.headers {
            call = call.header(*name, value);
        }
        call
    }
}

async fn all_kinds(world: &World, budi: &Buyer) -> Vec<Shown> {
    let key = world.db.key_with(budi, |key| key.cap = RP(1_000)).await;
    let device = world.device(budi, 50_000).await;
    let removed = world.device(budi, 50_000).await;
    let visit = world.visit(budi);
    let mine = world.account(&removed.access_token).me().await.unwrap().device.unwrap().id;
    world.accounts.remove_device(&visit, mine).await.unwrap();
    let mut changed = device.access_token.clone();
    let last = changed.pop().unwrap();
    changed.push(if last == 'a' { 'b' } else { 'a' });
    let code = world.form("/oauth/device/code", &[("client_id", "blance-cli")]).await.json();
    let full = world.token(budi, &Scope::ALL, 100_000).await;
    let mut kinds = vec![
        Shown { headers: Vec::new(), ..Shown::nothing_for("nothing", "") },
        Shown::nothing_for("an API key", key.secret.expose()),
        Shown::nothing_for("the key of a device", &device.api_key),
        Shown::nothing_for("a code of the code flow", code["device_code"].as_str().unwrap()),
        Shown::nothing_for("the token of a removed device", &removed.access_token),
        Shown::nothing_for("a token with one other letter", &changed),
        Shown::nothing_for("a token that nobody has", &format!("blc_pt_{}", random_base62(38))),
        Shown::new("a token in the wrong header", "x-api-key", full.clone()),
        Shown::new("a token as a password", "authorization", format!("Basic {full}")),
        Shown::new("a token as a cookie", "cookie", format!("__Host-blance={full}; token={full}")),
        Shown { is_bot: true, ..Shown::nothing_for("the bot's own token", BOT) },
        Shown::token("a device", &device.access_token, &Scope::ALL),
        Shown::token("a personal token", &full, &Scope::ALL),
    ];
    for scope in Scope::ALL {
        let token = world.token(budi, &[scope], 100_000).await;
        kinds.push(Shown::token(scope.as_str(), &token, &[scope]));
    }
    kinds
}

/// An address with ids that belong to nobody.
fn filled(path: &str) -> String {
    let id =
        if path.contains("/requests/") { Id::<Req>::random().to_string() } else { Id::<Key>::random().to_string() };
    path.replace("{id}", &id).replace("{person}", "4242")
}

/// What stands on every answer of ours.
fn is_ours(reply: &Reply, at: &str) {
    assert_eq!(reply.header("cache-control"), "no-store", "{at}");
    assert_eq!(reply.header("x-content-type-options"), "nosniff", "{at}");
    let id = reply.header("x-request-id");
    assert!(id.starts_with("req_"), "{at}: {id}");
    if reply.status >= 400 && !at.contains("/oauth/") && !at.contains(" /v1/") {
        assert_eq!(reply.json()["request_id"], id, "{at}");
    }
    for name in reply.headers.keys() {
        let name = name.as_str();
        assert!(name != "set-cookie" && !name.starts_with("access-control-"), "{at}: {name}");
    }
}

/// The status, without waiting for the end of a stream.
async fn knock(call: RequestBuilder) -> Reply {
    let answer = call.send().await.unwrap();
    let (status, headers) = (answer.status().as_u16(), answer.headers().clone());
    let is_stream = headers.get("content-type").is_some_and(|kind| kind == "text/event-stream");
    let text = if is_stream { String::new() } else { answer.text().await.unwrap() };
    Reply { status, headers, text }
}

fn check(route: &Route, shown: &Shown, reply: &Reply) {
    let at = format!("{} {} with {}", route.method, route.path, shown.what);
    is_ours(reply, &at);
    let wanted = match route.need {
        Need::Nothing => None,
        Need::Bot if shown.is_bot => None,
        Need::Token(scope) if shown.scopes.contains(&scope) => None,
        Need::Token(_) if !shown.scopes.is_empty() => Some(Code::ScopeMissing),
        Need::Token(_) | Need::Bot => Some(Code::TokenInvalid),
    };
    match wanted {
        Some(code) if route.path.starts_with("/v1/") => {
            assert_eq!(reply.status, code.info().http, "{at}: {reply:?}");
        }
        Some(code) => assert_eq!((reply.status, reply.code().as_str()), (code.info().http, code.as_str()), "{at}"),
        None => assert!(![401, 403, 405, 429].contains(&reply.status) && reply.status < 500, "{at}: {reply:?}"),
    }
}

#[tokio::test]
async fn e30_every_kind_of_token_opens_only_its_own_doors() {
    let world = World::new().await;
    let budi = world.buyer("budi").await;
    let kinds = all_kinds(&world, &budi).await;
    let mut net = 0_u32;
    // The rule of too many wrong tokens is for one network; here everybody has one of their own.
    let mut address = || {
        net += 1;
        format!("10.{}.{}.1", net / 250, net % 250)
    };
    let mut outside = account::routes();
    outside.extend(oauth::routes());
    for route in &outside {
        for shown in &kinds {
            let call = world.call(route.method.clone(), &filled(route.path)).header("x-real-ip", address());
            check(route, shown, &knock(shown.on(call)).await);
        }
    }
    let inside = bot::routes();
    for route in &inside {
        for shown in &kinds {
            check(route, shown, &knock(shown.on(world.knock(route.method.clone(), &filled(route.path)))).await);
        }
    }
    // What is behind one door is not behind the other, whatever is shown.
    for shown in &kinds {
        for route in &inside {
            let call = world.call(route.method.clone(), &filled(route.path)).header("x-real-ip", address());
            assert_eq!(knock(shown.on(call)).await.status, 404, "{} with {}", route.path, shown.what);
        }
        for route in &outside {
            let reply = knock(shown.on(world.knock(route.method.clone(), &filled(route.path)))).await;
            assert_eq!(reply.status, 404, "{} with {}", route.path, shown.what);
        }
    }
}

#[test]
fn security_5_the_scope_of_every_address() {
    let written = account::routes().iter().fold(String::new(), |all, route| {
        assert!(route.limit.is_some(), "{} has a limit", route.path);
        let Need::Token(scope) = route.need else { panic!("{} is open", route.path) };
        format!("{all}{} {} {}\n", scope.as_str(), route.method, route.path)
    });
    let wanted = "\
account:read GET /api/v1/me
account:read GET /api/v1/balance
account:read GET /api/v1/models
account:read GET /api/v1/requests/{id}
account:read GET /api/v1/requests
account:read GET /api/v1/usage
account:read GET /api/v1/floor
account:read GET /api/v1/live
keys:read GET /api/v1/keys
keys:read GET /api/v1/keys/{id}
keys:write POST /api/v1/keys
keys:write PATCH /api/v1/keys/{id}
keys:write DELETE /api/v1/keys/{id}
";
    assert_eq!(written, wanted);
    assert!(oauth::routes().iter().all(|route| route.need == Need::Nothing && route.limit.is_some()));
    assert!(bot::routes().iter().all(|route| route.need == Need::Bot));
}

#[tokio::test]
async fn security_5_no_token_reaches_a_secret_a_payment_or_another_device() {
    let world = World::new().await;
    let budi = world.buyer("budi").await;
    let token = world.token(&budi, &Scope::ALL, 100_000).await;
    let key = world.db.key(&budi).await;
    for path in [
        "/api/v1",
        "/api/v1/",
        &format!("/api/v1/keys/{}/reveal", key.id),
        &format!("/api/v1/keys/{}/secret", key.id),
        "/api/v1/devices",
        "/api/v1/tokens",
        "/api/v1/orders",
        "/api/v1/codes",
        "/api/v1/notices/settings", // names-ok: it must not exist
        "/api/v1/telegram",
        "/api/v1/export",
        "/api/v1//me",
        "/api/v1/me/",
        "/api/v1/ME",
        "/oauth/authorize",
    ] {
        for method in [Method::GET, Method::POST] {
            let reply = world.ask(&token, method, path).await;
            assert_eq!(reply.status, 404, "{path}");
            is_ours(&reply, path);
        }
    }
    let shown = world.ask(&token, Method::GET, &format!("/api/v1/keys/{}", key.id)).await;
    assert_eq!(shown.status, 200);
    assert!(!shown.text.contains(key.secret.expose().as_str()));
}

#[tokio::test]
async fn a_wrong_method_names_the_right_ones_in_the_form_of_its_door() {
    let world = World::new().await;
    let reply = Reply::of(world.call(Method::PUT, "/api/v1/keys")).await;
    reply.is(Code::MethodNotAllowed);
    is_ours(&reply, "/api/v1/keys");
    assert!(reply.header("allow").contains("GET") && reply.header("allow").contains("POST"), "{reply:?}");
    Reply::of(world.call(Method::OPTIONS, "/api/v1/me")).await.is(Code::MethodNotAllowed);
    let reply = Reply::of(world.call(Method::GET, "/oauth/token")).await;
    assert_eq!((reply.status, reply.json()["error"].as_str()), (405, Some("invalid_request")));
    // Another part of the website is not touched by this door.
    let other = Reply::of(world.call(Method::GET, "/somewhere")).await;
    assert!(other.status == 404 && other.header("x-request-id").is_empty(), "{other:?}");
}

#[tokio::test]
async fn e30_a_thing_of_somebody_else_is_answered_like_one_that_does_not_exist() {
    let world = World::new().await;
    let (budi, dewi) = (world.buyer("budi").await, world.buyer("dewi").await);
    let provider = world.db.provider("maker", "https://maker.example.com", "secret-1").await;
    let model = world.db.model("sample-1", provider).await;
    let key = world.db.key(&dewi).await;
    world.db.request(&key, &model, 100).await;
    let request: String = world.db.one("SELECT public_id FROM requests").await;
    let token = world.token(&budi, &Scope::ALL, 100_000).await;
    let gone = (Id::<Key>::random().to_string(), Id::<Req>::random().to_string());
    for (key, request) in [(key.id.to_string(), request), gone, ("key_x".into(), "../me".into())] {
        let change = serde_json::json!({"version": 1, "name": "mine"});
        for reply in [
            world.ask(&token, Method::GET, &format!("/api/v1/keys/{key}")).await,
            world.send(&token, Method::PATCH, &format!("/api/v1/keys/{key}"), &change).await,
            world.ask(&token, Method::DELETE, &format!("/api/v1/keys/{key}")).await,
            world.ask(&token, Method::GET, &format!("/api/v1/floor?key={key}")).await,
            world.ask(&token, Method::GET, &format!("/api/v1/requests/{}", request.replace('/', "%2F"))).await,
        ] {
            reply.is(Code::NotFound);
            assert_eq!(reply.message(), "There is nothing with this id in your account.");
        }
    }
    let theirs = format!("SELECT name || state FROM api_keys WHERE id = {}", key.row.0);
    assert!(world.db.one::<String>(theirs).await.ends_with("active"));
}

#[tokio::test]
async fn an_account_on_hold_and_a_token_that_is_too_old_open_nothing() {
    let world = World::new().await;
    let budi = world.buyer("budi").await;
    let token = world.token(&budi, &Scope::ALL, 100_000).await;
    world.db.sql("UPDATE users SET state = 'frozen'").await;
    let reply = world.ask(&token, Method::GET, "/api/v1/me").await;
    reply.is(Code::AccountOnHold);
    assert_eq!(reply.message(), "This account is on hold. Contact support.");
    world.db.sql("UPDATE users SET state = 'active'").await;
    assert_eq!(world.ask(&token, Method::GET, "/api/v1/me").await.status, 200);
    world.db.later(Duration::from_secs(91 * 86_400));
    let reply = world.ask(&token, Method::GET, "/api/v1/me").await;
    reply.is(Code::TokenInvalid);
    assert_eq!(reply.header("www-authenticate"), "Bearer");
}
