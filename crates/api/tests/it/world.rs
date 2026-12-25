//! One server with both doors, as the real one builds it, and a customer who uses it.

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::extract::Request;
use axum::middleware::{Next, from_fn};
use axum::response::Response;
use axum::routing::get;
use blance_accounts::config::{Config as AccountsConfig, Testing};
use blance_accounts::programs::{Allow, Authorize, NewToken, TokenForm};
use blance_accounts::{Accounts, Visit};
use blance_api::{Api, Config, Deps, Pace};
use blance_client::{Account, Http, Pause, Program};
use blance_common::{Clock as _, Country, Network, Origin, Secret, random_base62};
use blance_money::Micros;
use blance_relay::Relay;
use blance_relay::listen::{Limits, Listening};
use blance_shapes::{CapPeriod, ClientVersions, Code, Key, OAuthPaths, Scope, SiteInfo, TokenAnswer};
use blance_testkit::{Buyer, TestClock, TestDb, plain_client};
use data_encoding::BASE64URL_NOPAD;
use futures_util::future::BoxFuture;
use reqwest::header::HeaderMap;
use reqwest::{Method, RequestBuilder};
use serde_json::Value;
use sha2::{Digest as _, Sha256};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpListener;

pub const RP: fn(i64) -> Micros = Micros::rupiah;
/// What the bot shows.
pub const BOT: &str = "a-service-token-of-the-bot-0123456789";
pub const REDIRECT: &str = "http://127.0.0.1:49152/callback";

pub struct World {
    pub db: TestDb,
    pub accounts: Arc<Accounts>,
    /// `/api/v1` and `/oauth`
    pub outside: Listening,
    /// Only for the bot.
    pub inside: Listening,
    pub site: Origin,
    pub http: reqwest::Client,
}

/// What a door answered.
#[derive(Debug)]
pub struct Reply {
    pub status: u16,
    pub headers: HeaderMap,
    pub text: String,
}

impl Reply {
    pub async fn of(request: RequestBuilder) -> Self {
        let answer = request.send().await.unwrap();
        let (status, headers) = (answer.status().as_u16(), answer.headers().clone());
        Self { status, headers, text: answer.text().await.unwrap() }
    }

    pub fn json(&self) -> Value {
        serde_json::from_str(&self.text).unwrap_or_else(|_| panic!("no JSON: {self:?}"))
    }

    /// The code of an error, empty when there is none.
    pub fn code(&self) -> String {
        let body: Value = serde_json::from_str(&self.text).unwrap_or_default();
        body["error"]["code"].as_str().unwrap_or_default().to_owned()
    }

    pub fn message(&self) -> String {
        self.json()["error"]["message"].as_str().unwrap().to_owned()
    }

    /// The field that an error names.
    pub fn param(&self) -> String {
        self.json()["error"]["param"].as_str().unwrap_or_default().to_owned()
    }

    pub fn header(&self, name: &str) -> &str {
        self.headers.get(name).map_or("", |value| value.to_str().unwrap())
    }

    pub fn is(&self, code: Code) {
        assert_eq!((self.status, self.code().as_str()), (code.info().http, code.as_str()), "{self:?}");
    }
}

/// What the server puts in front of the public door: who is calling, as the edge reports it.
async fn network(mut request: Request, next: Next) -> Response {
    let network = who_calls(request.headers());
    request.extensions_mut().insert(network);
    next.run(request).await
}

fn who_calls(headers: &HeaderMap) -> Network {
    let read = |name: &str| headers.get(name).and_then(|v| v.to_str().ok()).map(str::to_owned);
    Network {
        ip: read("x-real-ip").map_or([203, 0, 113, 7].into(), |ip| ip.parse().unwrap()),
        country: Country::parse(read("cf-ipcountry").as_deref().unwrap_or("ID")),
        user_agent: read("user-agent").unwrap_or_default(),
        ray: String::new(),
    }
}

async fn port() -> (TcpListener, u16) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let port = listener.local_addr().unwrap().port();
    (listener, port)
}

/// Quick enough for a test.
pub fn quick() -> Pace {
    Pace { look: Duration::from_millis(20), ..Pace::default() }
}

impl World {
    pub async fn new() -> Self {
        Self::on(TestDb::new()).await
    }

    pub async fn on(db: TestDb) -> Self {
        Self::with(db, quick()).await
    }

    pub async fn with(db: TestDb, pace: Pace) -> Self {
        let ((outside, public), (inside, _)) = (port().await, port().await);
        let origin = |text: String| Origin::parse(&text).unwrap();
        let site = origin(format!("http://localhost:{public}"));
        let api = origin(format!("http://127.0.0.1:{public}"));
        let ops = origin("https://ops.example.ts.net:8443".to_owned());
        let testing = Testing { may_be_local: true, roots: Vec::new() };
        let accounts = AccountsConfig {
            breach_list: None,
            testing,
            ..AccountsConfig::new(site.clone(), api.clone(), ops.clone())
        };
        let accounts = Accounts::new(db.store.clone(), accounts);
        let (clock, start) = (db.clock.clone(), db.clock.now());
        let relay = blance_relay::Config::default().trusting_this_machine().with_skew(move || clock.now().since(start));
        let relay = Relay::new(relay, db.store.clone()).unwrap();
        relay.start().await.unwrap();
        db.store.take_active().await.unwrap();
        let bot_token = Some(Secret::new(BOT.to_owned()));
        let config = Config { site: site.clone(), ops, bot_token, pace };
        let deps = Deps { store: db.store.clone(), accounts: accounts.clone(), relay, config };
        let door = Api::new(deps);
        let info = SiteInfo {
            api_base: api.to_string(),
            site: site.to_string(),
            name: "Shop".to_owned(),
            oauth: OAuthPaths::default(),
            clients: ClientVersions::default(),
            telegram_bot: None,
            downloads: None,
        };
        // The website has other addresses on the same door.
        let website = Router::new().route("/.well-known/blance.json", get(async || axum::Json(info)));
        let router = website.merge(blance_api::public(door.clone())).layer(from_fn(network));
        let outside = Listening::start(outside, router, Limits::default()).unwrap();
        let inside = Listening::start(inside, blance_api::internal(door), Limits::default()).unwrap();
        Self { db, accounts, outside, inside, site, http: plain_client() }
    }

    /// A call at the public door.
    pub fn call(&self, method: Method, path: &str) -> RequestBuilder {
        self.http.request(method, format!("http://{}{path}", self.outside.addr()))
    }

    /// The same with a token.
    pub async fn ask(&self, token: &str, method: Method, path: &str) -> Reply {
        Reply::of(self.call(method, path).bearer_auth(token)).await
    }

    pub async fn send(&self, token: &str, method: Method, path: &str, body: &Value) -> Reply {
        Reply::of(self.call(method, path).bearer_auth(token).json(body)).await
    }

    /// A call at the bot's door, with whatever the caller shows.
    pub fn knock(&self, method: Method, path: &str) -> RequestBuilder {
        self.http.request(method, format!("http://{}{path}", self.inside.addr()))
    }

    /// A call of the bot.
    pub async fn bot(&self, method: Method, path: &str, body: Option<&Value>) -> Reply {
        let call = self.knock(method, path).bearer_auth(BOT);
        Reply::of(body.iter().fold(call, |call, body| call.json(body))).await
    }

    /// `POST /oauth/…` as a form.
    pub async fn form(&self, path: &str, fields: &[(&str, &str)]) -> Reply {
        let body = url::form_urlencoded::Serializer::new(String::new()).extend_pairs(fields).finish();
        let call = self.call(Method::POST, path).header("content-type", "application/x-www-form-urlencoded");
        Reply::of(call.body(body)).await
    }

    /// A customer who has just signed in.
    pub async fn buyer(&self, name: &str) -> Buyer {
        self.db.customer_with(name, |new| new.credit = RP(1_000_000)).await
    }

    pub fn visit(&self, buyer: &Buyer) -> Visit {
        let mut visit = self.db.visit(buyer);
        visit.network = Network { ip: [203, 0, 113, 7].into(), country: Country::parse("ID"), ..Network::local() };
        visit
    }

    /// A personal token.
    pub async fn token(&self, buyer: &Buyer, scopes: &[Scope], rupiah: i64) -> String {
        let new = NewToken {
            name: "deploy".to_owned(),
            scopes: scopes.to_vec(),
            allowance: RP(rupiah),
            ..NewToken::default()
        };
        let made = self.accounts.create_token(&self.visit(buyer), new, None).await.unwrap();
        made.secret.expose().clone()
    }

    /// Allows a program on the website, and returns the form it sends then.
    pub async fn allowed(&self, buyer: &Buyer, rupiah: i64) -> TokenForm {
        let verifier = random_base62(43);
        let ask = Authorize {
            client_id: "blance-cli".to_owned(),
            redirect_uri: REDIRECT.to_owned(),
            response_type: "code".to_owned(),
            code_challenge: BASE64URL_NOPAD.encode(&Sha256::digest(verifier.as_bytes())),
            code_challenge_method: "S256".to_owned(),
            state: "s".to_owned(),
            scope: "account:read keys:read keys:write".to_owned(),
            device_name: "budi-laptop".to_owned(),
        };
        let allow = Allow { cap: RP(rupiah), period: CapPeriod::Month, keys_write: true, same_person: true };
        let address = self.accounts.approve_program(&self.visit(buyer), ask, allow).await.unwrap();
        let code = address.expose().split_once("?code=").unwrap().1.split_once('&').unwrap().0.to_owned();
        TokenForm {
            grant_type: "authorization_code".to_owned(),
            client_id: "blance-cli".to_owned(),
            code,
            code_verifier: verifier,
            redirect_uri: REDIRECT.to_owned(),
            ..TokenForm::default()
        }
    }

    /// A device that has signed in.
    pub async fn device(&self, buyer: &Buyer, rupiah: i64) -> TokenAnswer {
        self.accounts.exchange(self.allowed(buyer, rupiah).await).await.unwrap()
    }

    /// The client library, as the command line uses it. Instead of waiting it moves the clock that the server has too.
    pub fn library(&self) -> Http {
        let clock = self.db.clock.clone();
        let pause = Arc::new(MovesTheClock(clock.clone()));
        Http::builder(Program::Cli, "1.0.0").clock(Arc::new(clock)).pause(pause).build().unwrap()
    }

    pub fn account(&self, token: &str) -> Account {
        Account::new(&self.library(), &self.site, Secret::new(token.to_owned()))
    }

    /// Changes a setting, in force at once.
    pub async fn set(&self, key: &'static str, value: Value) {
        self.db
            .write(move |tx| {
                blance_store::settings::set(tx, key, &value, "test").unwrap();
                Ok(())
            })
            .await;
    }

    pub async fn keys(&self, token: &str) -> Vec<Key> {
        self.account(token).keys().await.unwrap().keys
    }
}

struct MovesTheClock(TestClock);

impl Pause for MovesTheClock {
    fn wait(&self, time: Duration) -> BoxFuture<'static, ()> {
        self.0.advance(time);
        Box::pin(tokio::task::yield_now())
    }
}

/// Reads a typed answer.
pub fn typed<T: serde::de::DeserializeOwned>(reply: &Reply) -> T {
    assert!((200..300).contains(&reply.status), "{reply:?}");
    serde_json::from_str(&reply.text).unwrap()
}

/// A call with an address that no library would send. Gives status line, head and body.
pub async fn raw(addr: std::net::SocketAddr, text: &str) -> String {
    let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
    stream.write_all(text.as_bytes()).await.unwrap();
    let mut all = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(20), stream.read_to_end(&mut all)).await;
    String::from_utf8_lossy(&all).into_owned()
}
