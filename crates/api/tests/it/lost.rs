//! The connection breaks after the server has done the work. What the client library believes then must be true.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::extract::Request;
use axum::response::Response;
use blance_accounts::programs::{Allow, Authorize};
use blance_client::signin::{SignInError, Wish, browser};
use blance_client::{Account, Base, Inside, Site};
use blance_common::{Origin, Secret};
use blance_shapes::{CapPeriod, KeyChange, KeyState, KeySwitch, LinkClaim, NewKey, Scope};
use futures_util::stream;
use reqwest::Method;
use tokio::net::TcpListener;

use crate::world::{BOT, RP, World, raw};

const KEYS: &str = "/api/v1/keys";

/// Stands between the library and the server. The next call that fits is done, and its answer breaks off on the way.
struct Between {
    port: u16,
    lose: Arc<Mutex<Option<(Method, &'static str)>>>,
}

impl Between {
    async fn to(world: &World, server: SocketAddr) -> Self {
        let lose = Arc::new(Mutex::new(None));
        let (http, rule) = (world.http.clone(), lose.clone());
        let router =
            Router::new().fallback(move |request: Request| pass_on(http.clone(), rule.clone(), server, request));
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move { axum::serve(listener, router).await });
        Self { port, lose }
    }

    fn lose(&self, method: Method, path: &'static str) {
        *self.lose.lock().unwrap() = Some((method, path));
    }

    fn has_lost(&self) -> bool {
        self.lose.lock().unwrap().is_none()
    }

    fn origin(&self) -> Origin {
        Origin::parse(&format!("http://localhost:{}", self.port)).unwrap()
    }
}

async fn pass_on(
    http: reqwest::Client,
    rule: Arc<Mutex<Option<(Method, &'static str)>>>,
    server: SocketAddr,
    request: Request,
) -> Response {
    let (mut parts, body) = request.into_parts();
    parts.headers.remove("host");
    parts.headers.remove("content-length");
    let path = parts.uri.path_and_query().unwrap().as_str();
    let call = http.request(parts.method.clone(), format!("http://{server}{path}")).headers(parts.headers);
    let answer = call.body(to_bytes(body, 1 << 20).await.unwrap()).send().await.unwrap();
    let (status, mut headers) = (answer.status(), answer.headers().clone());
    headers.remove("transfer-encoding");
    let bytes = answer.bytes().await.unwrap();
    let is_lost = rule.lock().unwrap().take_if(|(m, start)| *m == parts.method && path.starts_with(*start)).is_some();
    let mut answer = Response::new(Body::from(bytes.clone()));
    if is_lost {
        headers.remove("content-length");
        let begun = bytes.slice(..bytes.len().min(5));
        *answer.body_mut() = Body::from_stream(stream::iter([Ok(begun), Err(std::io::Error::other("cut"))]));
    }
    (*answer.status_mut(), *answer.headers_mut()) = (status, headers);
    answer
}

#[tokio::test]
async fn a_change_of_a_key_that_was_done_is_never_reported_as_failed() {
    let world = World::new().await;
    let budi = world.buyer("budi").await;
    let provider = world.db.provider("maker", "https://maker.example.com", "secret-1").await;
    for model in ["sample-1", "sample-2"] {
        world.db.model(model, provider).await;
    }
    let token = world.token(&budi, &Scope::ALL, 100_000).await;
    let between = Between::to(&world, world.outside.addr()).await;
    let account = Account::new(&world.library(), &between.origin(), Secret::new(token.clone()));
    let new = NewKey {
        name: "ci".into(),
        cap_idr_micro: Some(RP(50_000)),
        cap_period: CapPeriod::Month,
        models: None,
        addresses: None,
        expires_at: None,
    };
    between.lose(Method::POST, KEYS);
    let mut key = account.create_key(&new).await.unwrap().key;
    assert!(between.has_lost());
    assert_eq!(world.keys(&token).await.len(), 1);
    let none = KeyChange::default;
    let list = |items: &[&str]| Some(Some(items.iter().map(|item| (*item).to_owned()).collect()));
    for (what, steps, change) in [
        ("a name", 1, KeyChange { name: Some(" one ".into()), ..none() }),
        ("a cap", 1, KeyChange { cap_idr_micro: Some(RP(40_000)), ..none() }),
        ("a name and a cap", 1, KeyChange { name: Some("two".into()), cap_idr_micro: Some(RP(30_000)), ..none() }),
        (
            "a cap and a pause",
            1,
            KeyChange { cap_idr_micro: Some(RP(20_000)), switch: Some(KeySwitch::Paused), ..none() },
        ),
        ("a second pause", 0, KeyChange { switch: Some(KeySwitch::Paused), stop_running: true, ..none() }),
        ("running again", 1, KeyChange { switch: Some(KeySwitch::Working), ..none() }),
        ("addresses", 1, KeyChange { addresses: list(&["203.0.113.7", " 10.1.2.3/8", "2001:DB8::1"]), ..none() }),
        ("models", 1, KeyChange { models: list(&["sample-2", "sample-1", "sample-2"]), ..none() }),
        ("nothing new", 0, KeyChange { name: Some("two".into()), ..none() }),
    ] {
        between.lose(Method::PATCH, KEYS);
        let told = account.change_key(key.id, &KeyChange { version: key.version, ..change }).await;
        assert!(between.has_lost());
        let told = told.unwrap_or_else(|error| panic!("{what}: {error}"));
        assert_eq!(told.version, key.version + steps, "{what}: one change is one step");
        key = world.account(&token).key(key.id).await.unwrap();
        assert_eq!(told, key, "{what}");
    }
    between.lose(Method::DELETE, KEYS);
    account.delete_key(key.id).await.unwrap();
    assert!(between.has_lost() && world.keys(&token).await.is_empty());
}

#[tokio::test]
async fn clients_7_3_a_lost_answer_in_the_browser_flow_leaves_no_device_behind() {
    let world = World::new().await;
    let budi = world.buyer("budi").await;
    let between = Between::to(&world, world.outside.addr()).await;
    let http = world.library();
    let mut site = Site::find(&http, &world.site).await.unwrap();
    // The same site, reached through a connection that breaks.
    site.origin = between.origin();
    let pending = browser::begin(&http, &site, &Wish::everything("budi-laptop")).await.unwrap();
    let page = url::Url::parse(&pending.address).unwrap();
    let asked: HashMap<String, String> = page.query_pairs().into_owned().collect();
    let field = |name: &str| asked[name].clone();
    let asked = Authorize {
        client_id: field("client_id"),
        redirect_uri: field("redirect_uri"),
        response_type: field("response_type"),
        code_challenge: field("code_challenge"),
        code_challenge_method: field("code_challenge_method"),
        state: field("state"),
        scope: field("scope"),
        device_name: field("device_name"),
    };
    let allow = Allow { cap: RP(50_000), period: CapPeriod::Month, keys_write: true, same_person: true };
    let back = world.accounts.approve_program(&world.visit(&budi), asked, allow).await.unwrap();
    let back = url::Url::parse(back.expose()).unwrap();
    let port = back.port().unwrap();
    let visit = format!("GET {}?{} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n", back.path(), back.query().unwrap());
    between.lose(Method::POST, "/oauth/token");
    let (told, _) = tokio::join!(pending.finish(), raw(([127, 0, 0, 1], port).into(), &visit));
    assert!(matches!(told, Err(SignInError::Spoiled)) && between.has_lost());
    assert_eq!(world.db.one::<i64>("SELECT count(*) FROM devices").await, 1, "the first call had arrived");
    let left = "SELECT (SELECT count(*) FROM devices WHERE ended_at IS NULL)
                       + (SELECT count(*) FROM api_keys WHERE state = 'active')";
    assert_eq!(world.db.one::<i64>(left).await, 0);
}

#[tokio::test]
async fn accounts_17_the_bot_hears_the_truth_when_it_asks_again() {
    let world = World::new().await;
    let budi = world.buyer("budi").await;
    let key = world.db.key(&budi).await;
    let (id, code) = crate::bot::offer(&world, &budi).await;
    let between = Between::to(&world, world.inside.addr()).await;
    let base = Base::inside(&format!("http://127.0.0.1:{}", between.port)).unwrap();
    let bot = Inside::new(&world.library(), base, Secret::new(BOT.to_owned()));
    between.lose(Method::POST, "/internal/telegram/links");
    let claim =
        LinkClaim { code, telegram_user_id: 77, name: "Budi".to_owned(), username: None, language: "id".to_owned() };
    let user = bot.claim_link(&claim).await.unwrap();
    assert!(user.link_id == id && !user.linked && between.has_lost());
    world.accounts.allow_telegram(&world.visit(&budi), id).await.unwrap();
    between.lose(Method::POST, "/internal/telegram/users/77/keys");
    assert_eq!(bot.pause_key(77, key.id).await.unwrap().key.state, KeyState::Paused);
    assert!(between.has_lost());
    between.lose(Method::POST, "/internal/telegram/users/77/keys");
    assert_ne!(bot.resume_key(77, key.id).await.unwrap().state, KeyState::Paused);
    assert!(between.has_lost());
    between.lose(Method::DELETE, "/internal/telegram/users/77");
    bot.unlink(77).await.unwrap();
    assert!(between.has_lost());
    assert_eq!(world.db.one::<i64>("SELECT count(*) FROM telegram_links WHERE state = 'linked'").await, 0);
}
