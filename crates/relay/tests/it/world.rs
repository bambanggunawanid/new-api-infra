//! A small service: a real database, stand-ins for the providers, the model API behind a real port.

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::extract::Request;
use axum::middleware::{Next, from_fn};
use axum::response::Response;
use blance_common::{Clock as _, Country, Id, Network, ProviderId, Req};
use blance_money::Micros;
use blance_relay::listen::{Limits, Listening};
use blance_relay::{Config, Relay, routes};
use blance_store::StoreError;
use blance_testkit::{Buyer, MockModel, TestCa, TestDb, TestKey, TestModel, TestProvider, plain_client};
use rusqlite::OptionalExtension as _;
use serde_json::{Value, json};
use tokio::net::TcpListener;

pub const RP: fn(i64) -> Micros = Micros::rupiah;

/// How long a test waits for something before it fails. Whoever waits goes on as soon as it is there, so a long time costs
/// nothing, and a busy machine makes no test fail.
pub const PATIENCE: Duration = Duration::from_secs(30);

/// The service and somebody who uses it.
pub struct World {
    pub db: TestDb,
    pub relay: Arc<Relay>,
    pub door: Listening,
    pub http: reqwest::Client,
}

/// A customer with a key, and a model that a provider serves.
pub struct Shop {
    pub world: World,
    pub maker: MockModel,
    pub provider: TestProvider,
    pub model: TestModel,
    pub buyer: Buyer,
    pub key: TestKey,
}

/// What the server puts in front of the door: who is calling, as the edge reports it.
async fn network(mut request: Request, next: Next) -> Response {
    let network = who_calls(request.headers());
    request.extensions_mut().insert(network);
    next.run(request).await
}

fn who_calls(headers: &reqwest::header::HeaderMap) -> Network {
    let read = |name: &str| headers.get(name).and_then(|v| v.to_str().ok()).map(str::to_owned);
    Network {
        ip: read("x-real-ip").map_or([203, 0, 113, 7].into(), |ip| ip.parse().unwrap()),
        country: Country::parse(read("cf-ipcountry").as_deref().unwrap_or("ID")),
        user_agent: read("user-agent").unwrap_or_default(),
        ray: String::new(),
    }
}

pub async fn door(relay: &Arc<Relay>, limits: Limits) -> Listening {
    let router: Router = routes(relay.clone()).layer(from_fn(network));
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    Listening::start(listener, router, limits).unwrap()
}

/// Settings for tests: providers on this machine, and waiting times that follow the clock of the database.
pub fn config(db: &TestDb) -> Config {
    let (clock, start) = (db.clock.clone(), db.clock.now());
    Config::default()
        .trusting_this_machine()
        .with_roots(TestCa::shared().roots())
        .with_skew(move || clock.now().since(start))
}

impl World {
    pub async fn on(db: TestDb) -> Self {
        let relay = Relay::new(config(&db), db.store.clone()).unwrap();
        relay.start().await.unwrap();
        let door = door(&relay, Limits::default()).await;
        Self { db, relay, door, http: plain_client() }
    }

    pub fn url(&self, path: &str) -> String {
        format!("http://{}{path}", self.door.addr())
    }

    pub fn post(&self, path: &str, key: &TestKey, body: &Value) -> reqwest::RequestBuilder {
        self.http.post(self.url(path)).header("authorization", key.bearer()).json(body)
    }

    /// Waits until a request is settled and returns its row.
    pub async fn row(&self, id: Id<Req>) -> Row {
        let db = self.db.clone();
        blance_testkit::eventually(PATIENCE, async || {
            let row = db.read(move |c| Row::read(c, id)).await;
            row.filter(|row| row.state != "running")
        })
        .await
    }

    /// Nothing is left over: no hold, no running request, and every sum is right.
    pub async fn is_clean(&self) {
        let db = self.db.clone();
        blance_testkit::eventually(PATIENCE, async || {
            db.one::<i64>("SELECT count(*) FROM holds").await == 0 && self.relay.in_flight() == 0
        })
        .await;
        self.db.is_sound().await;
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

    /// Waits until this many requests run.
    pub async fn running(&self, count: usize) {
        blance_testkit::eventually(PATIENCE, async || self.relay.in_flight() == count).await;
    }

    /// Does the work of a job once.
    pub async fn job(&self, name: &str) -> Result<(), String> {
        let jobs = self.relay.jobs();
        let job = jobs.iter().find(|job| job.name == name).unwrap_or_else(|| panic!("no job {name}"));
        (job.run)(self.db.store.now()).await
    }

    /// The operators were sent this many messages whose dedupe key begins like this.
    pub async fn told_operators(&self, about: &str, count: i64) {
        let sql = format!("SELECT count(*) FROM outbox WHERE channel = 'telegram_ops' AND dedupe_key LIKE '{about}%'");
        blance_testkit::eventually(PATIENCE, async || self.db.one::<i64>(sql.clone()).await == count).await;
    }

    /// Refusals are written once a second.
    pub async fn refusals(&self, sql: &str) -> i64 {
        self.db.one(format!("SELECT coalesce(sum(count), 0) FROM refusals WHERE {sql}")).await
    }
}

/// The answer's request id.
pub fn id_of(answer: &reqwest::Response) -> Id<Req> {
    assert_eq!(answer.headers()["request-id"], answer.headers()["x-request-id"]);
    answer.headers()["request-id"].to_str().unwrap().parse().unwrap()
}

/// A row of `requests`, as far as these tests look at it.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub state: String,
    pub http_status: Option<i64>,
    pub error_code: Option<String>,
    pub stop_reason: Option<String>,
    pub input: i64,
    pub output: i64,
    pub thinking: i64,
    pub estimated: bool,
    pub limit_asked: Option<i64>,
    pub limit_sent: Option<i64>,
    pub hold_first: Micros,
    pub hold_last: Micros,
    pub cost: Micros,
    pub absorbed: Micros,
    pub provider: i64,
    pub client: Option<String>,
    pub first_byte: bool,
    pub upstream_id: Option<String>,
    pub core_us: Option<i64>,
    pub endpoint: String,
    pub streamed: bool,
}

impl Row {
    fn read(c: &blance_store::Conn, id: Id<Req>) -> Result<Option<Self>, StoreError> {
        let sql = "SELECT state, http_status, error_code, stop_reason,
                          tokens_plain + tokens_write_5m + tokens_write_1h + tokens_read, tokens_out, tokens_thinking,
                          estimated, limit_asked, limit_sent, hold_first, hold_last, cost, absorbed, provider_id, client,
                          first_byte_at IS NOT NULL, upstream_id, core_us, endpoint, streamed
                   FROM requests WHERE public_id = ?1";
        let row = c.prepare(sql)?.query_row([id], |r| {
            Ok(Self {
                state: r.get(0)?,
                http_status: r.get(1)?,
                error_code: r.get(2)?,
                stop_reason: r.get(3)?,
                input: r.get(4)?,
                output: r.get(5)?,
                thinking: r.get(6)?,
                estimated: r.get(7)?,
                limit_asked: r.get(8)?,
                limit_sent: r.get(9)?,
                hold_first: r.get(10)?,
                hold_last: r.get(11)?,
                cost: r.get(12)?,
                absorbed: r.get(13)?,
                provider: r.get(14)?,
                client: r.get(15)?,
                first_byte: r.get(16)?,
                upstream_id: r.get(17)?,
                core_us: r.get(18)?,
                endpoint: r.get(19)?,
                streamed: r.get(20)?,
            })
        });
        Ok(row.optional()?)
    }

    /// State, input, output, cost in whole rupiah: every token costs Rp 1 in these tests.
    pub fn sums(&self) -> (&str, i64, i64, i64) {
        assert_eq!(self.cost.get() % 1_000_000, 0);
        (&self.state, self.input, self.output, self.cost.whole_rupiah())
    }
}

/// One user turn with this text.
pub fn message(model: &str, text: &str) -> Value {
    json!({"model": model, "max_tokens": 100, "messages": [{"role": "user", "content": text}]})
}

pub fn chat(model: &str, text: &str) -> Value {
    json!({"model": model, "max_completion_tokens": 100, "messages": [{"role": "user", "content": text}]})
}

pub fn responses(model: &str, text: &str) -> Value {
    json!({"model": model, "max_output_tokens": 100, "input": text})
}

/// Reads an answer until its text has this word.
pub async fn read_until(answer: &mut reqwest::Response, text: &mut String, word: &str) {
    while !text.contains(word) {
        let piece = tokio::time::timeout(PATIENCE, answer.chunk()).await;
        let piece = piece.unwrap_or_else(|_| panic!("no {word} in {text}")).unwrap();
        text.push_str(std::str::from_utf8(&piece.unwrap_or_else(|| panic!("{text} ended without {word}"))).unwrap());
    }
}

/// The three formats, each with a small request.
pub fn formats() -> [(&'static str, Value); 3] {
    [
        ("/v1/messages", message("m-1", "halo")),
        ("/v1/chat/completions", chat("m-1", "halo")),
        ("/v1/responses", responses("m-1", "halo")),
    ]
}

/// A shop whose provider speaks this format.
pub async fn shop_for(path: &str) -> Shop {
    if path == "/v1/messages" { Shop::open().await } else { Shop::openai().await }
}

/// How many events a provider sends here before its first word.
pub fn events_before_text(path: &str) -> usize {
    match path {
        "/v1/messages" => 3,
        "/v1/responses" => 4,
        _ => 1,
    }
}

/// The same with `stream`.
pub fn streamed(mut body: Value) -> Value {
    body["stream"] = true.into();
    body
}

impl Shop {
    /// Credit of Rp 1.000.000, a key with a cap of Rp 900.000, a model of Anthropic's kind where a token costs Rp 1.
    pub async fn open() -> Self {
        Self::with(MockModel::start().await, "anthropic", "custom").await
    }

    /// The same with OpenAI itself.
    pub async fn openai() -> Self {
        Self::with(MockModel::start().await, "openai", "openai").await
    }

    pub async fn with(maker: MockModel, wire: &'static str, preset: &str) -> Self {
        let db = TestDb::new();
        let (url, secret, preset) = (maker.url(), maker.key().to_owned(), preset.to_owned());
        let provider = db
            .provider_with("Maker One", |new| {
                (new.wire, new.preset, new.base_url, new.secret) = (wire, preset, url, secret);
            })
            .await;
        let model = db.model("m-1", provider).await;
        let buyer = db.customer_with("ann", |new| new.credit = RP(1_000_000)).await;
        let key = db.key_with(&buyer, |key| key.cap = RP(900_000)).await;
        Self { world: World::on(db).await, maker, provider, model, buyer, key }
    }

    pub fn post(&self, path: &str, body: &Value) -> reqwest::RequestBuilder {
        self.world.post(path, &self.key, body)
    }

    /// Lets another provider serve the model too, under this name.
    pub async fn route(&self, provider: ProviderId, name: &'static str, priority: i64) {
        let model = self.model.id;
        self.world
            .db
            .write(move |tx| {
                let sql =
                    "INSERT INTO routes (model_id, provider_id, upstream_model, priority) VALUES (?1, ?2, ?3, ?4)";
                tx.execute(sql, (model, provider, name, priority))?;
                Ok(())
            })
            .await;
    }

    /// The provider gets another address. Its key belongs to the old one, so it is sealed again.
    pub async fn provider_moves_to(&self, url: String) {
        let (id, key, secret) = (self.provider.id, self.provider.key, self.maker.key().to_owned());
        self.world
            .db
            .write(move |tx| {
                let place = blance_store::places::provider_key(key, &url)?;
                let sealed = tx.seal(blance_vault::Purpose::Provider, &place, secret.as_bytes())?;
                tx.execute("UPDATE provider_keys SET secret_enc = ?1 WHERE id = ?2", (sealed, key))?;
                tx.execute("UPDATE providers SET base_url = ?1 WHERE id = ?2", (url, id))?;
                Ok(())
            })
            .await;
    }

    /// Adds a provider of the same kind that serves the model with this priority. The first one has 1.
    pub async fn second_maker(&self, priority: i64) -> (MockModel, TestProvider) {
        let maker = MockModel::start().await;
        let sql = format!("SELECT wire FROM providers WHERE id = {}", self.provider.id.0);
        let wire = if self.world.db.one::<String>(sql).await == "openai" { "openai" } else { "anthropic" };
        let (url, secret) = (maker.url(), maker.key().to_owned());
        let preset = if wire == "openai" { "openai" } else { "custom" }.to_owned();
        let new = self.world.db.provider_with("Maker Two", |new| {
            (new.wire, new.preset, new.base_url, new.secret) = (wire, preset, url, secret);
        });
        let provider = new.await;
        self.route(provider.id, "m-1", priority).await;
        (maker, provider)
    }

    /// Sends a request and reads the whole answer.
    pub async fn ask(&self, path: &str, body: &Value) -> Told {
        self.ask_with(&self.key, path, body).await
    }

    /// The same with another key.
    pub async fn ask_with(&self, key: &TestKey, path: &str, body: &Value) -> Told {
        Told::read(self.world.post(path, key, body).send().await.unwrap()).await
    }

    /// The key of somebody else, who has plenty of credit.
    pub async fn neighbour(&self) -> TestKey {
        let other = self.world.db.customer_with("neighbour", |new| new.credit = RP(1_000_000)).await;
        self.world.db.key_with(&other, |key| key.cap = RP(900_000)).await
    }
}

/// An answer that was read to its end.
#[derive(Debug)]
pub struct Told {
    pub id: Id<Req>,
    pub status: u16,
    pub headers: reqwest::header::HeaderMap,
    pub text: String,
    /// The connection broke before the end.
    pub broken: bool,
}

impl Told {
    pub async fn read(mut answer: reqwest::Response) -> Self {
        let (id, status, headers) = (id_of(&answer), answer.status().as_u16(), answer.headers().clone());
        let (mut bytes, mut broken) = (Vec::new(), false);
        loop {
            match answer.chunk().await {
                Ok(Some(chunk)) => bytes.extend_from_slice(&chunk),
                Ok(None) => break,
                Err(_) => {
                    broken = true;
                    break;
                }
            }
        }
        Self { id, status, headers, text: String::from_utf8(bytes).unwrap(), broken }
    }

    pub fn json(&self) -> Value {
        serde_json::from_str(&self.text).unwrap_or_else(|error| panic!("{error}: {}", self.text))
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).and_then(|value| value.to_str().ok())
    }

    /// The events of a stream: name and data.
    pub fn events(&self) -> Vec<(String, Value)> {
        events(&self.text)
    }

    /// The code of an error in either dialect.
    pub fn code(&self) -> String {
        let body = self.json();
        let code = body.pointer("/error/details/error_code").or_else(|| body.pointer("/error/code"));
        code.and_then(Value::as_str).unwrap_or_else(|| panic!("no code in {body}")).to_owned()
    }

    pub fn message(&self) -> String {
        self.json()["error"]["message"].as_str().unwrap().to_owned()
    }
}

pub fn events(text: &str) -> Vec<(String, Value)> {
    let mut reader = blance_wire::sse::Reader::new(1 << 20);
    reader.push(text.as_bytes());
    reader.finish();
    std::iter::from_fn(|| reader.next())
        .map(|event| (event.name, serde_json::from_str(&event.data).unwrap_or(Value::String(event.data))))
        .collect()
}
