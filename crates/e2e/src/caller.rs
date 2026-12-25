//! Somebody with a key who asks models, and what the database says about each request afterwards.

use std::time::Duration;

use blance_common::{Id, Req};
use blance_money::Micros;
use blance_testkit::{TestKey, eventually};
use http::HeaderMap;
use reqwest::{Client, RequestBuilder, Response};
use serde_json::{Value, json};

use crate::{Slot, Stack};

/// How long a test waits for something before it fails. Whoever waits goes on as soon as it is there.
pub const PATIENCE: Duration = Duration::from_secs(60);

/// A program of a customer that talks to the model API.
#[derive(Clone, Debug)]
pub struct Caller {
    http: Client,
    base: String,
    headers: Vec<(&'static str, String)>,
    pub key: TestKey,
}

impl Stack {
    /// Comes through the edge, as everybody does.
    pub fn caller(&self, key: &TestKey) -> Caller {
        let http = Client::builder().tls_certs_only([]).no_proxy().build().unwrap();
        Caller { http, base: self.api.clone(), headers: Vec::new(), key: key.clone() }
    }

    /// Comes to one of two servers, with what the edge would have added.
    pub fn caller_at(&self, slot: Slot, key: &TestKey) -> Caller {
        let [public, _, _] = self.listeners(slot);
        let host = self.api.trim_start_matches("http://").to_owned();
        let from = [("host", host), ("x-blance-door", "api".into()), ("x-real-ip", "203.0.113.7".into())];
        let headers = from.into_iter().chain([("cf-ipcountry", "ID".to_owned())]).collect();
        Caller { base: public, headers, ..self.caller(key) }
    }

    /// Waits until a request is settled and returns its row.
    pub async fn row(&self, id: Id<Req>) -> Row {
        let sql = "SELECT state, http_status, error_code, tokens_plain + tokens_write_5m + tokens_write_1h + tokens_read,
                          tokens_out, estimated, limit_asked, limit_sent, hold_first, hold_last, cost, absorbed, provider_id
                   FROM requests WHERE public_id = ?1 AND state <> 'running'";
        eventually(PATIENCE, || {
            self.db.read(move |c| {
                let mut statement = c.prepare(sql)?;
                let mut rows = statement.query([id])?;
                let Some(r) = rows.next()? else { return Ok(None) };
                Ok(Some(Row {
                    state: r.get(0)?,
                    http_status: r.get(1)?,
                    error_code: r.get(2)?,
                    input: r.get(3)?,
                    output: r.get(4)?,
                    estimated: r.get(5)?,
                    limit_asked: r.get(6)?,
                    limit_sent: r.get(7)?,
                    hold_first: r.get(8)?,
                    hold_last: r.get(9)?,
                    cost: r.get(10)?,
                    absorbed: r.get(11)?,
                    provider: r.get(12)?,
                }))
            })
        })
        .await
    }

    /// Nothing is left over: no hold, no running request, and every sum is right.
    pub async fn is_clean(&self) {
        let left = "SELECT (SELECT count(*) FROM holds) + (SELECT count(*) FROM requests WHERE state = 'running')";
        eventually(PATIENCE, || async { self.db.one::<i64>(left).await == 0 }).await;
        self.db.is_sound().await;
    }

    /// Waits until this many requests run.
    pub async fn running(&self, count: i64) {
        let running = "SELECT count(*) FROM requests WHERE state = 'running'";
        eventually(PATIENCE, || async { self.db.one::<i64>(running).await == count }).await;
    }

    /// Runs what the host tool or an operator types on the machine.
    pub async fn say(&self, slot: Slot, args: &[&str]) -> String {
        self.command(slot, args).await.good()
    }
}

impl Caller {
    /// The same program in another country. `None`: nobody knows where. Only for [`Stack::caller_at`]: the edge of the harness
    /// always says something.
    pub fn in_country(&self, country: Option<&str>) -> Self {
        let mut other = self.clone();
        other.headers.retain(|(name, _)| *name != "cf-ipcountry");
        other.headers.extend(country.map(|country| ("cf-ipcountry", country.to_owned())));
        other
    }

    pub fn request(&self, method: http::Method, path: &str) -> RequestBuilder {
        let request = self.http.request(method, format!("{}{path}", self.base));
        self.headers.iter().fold(request, |request, (name, value)| request.header(*name, value))
    }

    pub fn post(&self, path: &str, body: &Value) -> RequestBuilder {
        self.send(path, body.to_string())
    }

    /// Any bytes as a body.
    pub fn send(&self, path: &str, body: impl Into<reqwest::Body>) -> RequestBuilder {
        let request = self.request(http::Method::POST, path).header("authorization", self.key.bearer());
        request.header("content-type", "application/json").body(body)
    }

    /// Sends a request and reads the whole answer.
    pub async fn ask(&self, path: &str, body: &Value) -> Told {
        Told::read(self.post(path, body).send().await.unwrap()).await
    }

    pub async fn get(&self, path: &str) -> Told {
        let request = self.request(http::Method::GET, path).header("authorization", self.key.bearer());
        Told::read(request.send().await.unwrap()).await
    }
}

/// A row of `requests`, as far as these tests look at it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub state: String,
    pub http_status: Option<i64>,
    pub error_code: Option<String>,
    pub input: i64,
    pub output: i64,
    pub estimated: bool,
    pub limit_asked: Option<i64>,
    pub limit_sent: Option<i64>,
    pub hold_first: Micros,
    pub hold_last: Micros,
    pub cost: Micros,
    pub absorbed: Micros,
    pub provider: i64,
}

impl Row {
    /// State, input, output, cost in whole rupiah: every token of the model on sale costs Rp 1.
    pub fn sums(&self) -> (&str, i64, i64, i64) {
        assert_eq!(self.cost.get() % 1_000_000, 0);
        (&self.state, self.input, self.output, self.cost.whole_rupiah())
    }
}

/// The number of a request, which every answer has.
#[track_caller]
pub fn id_of(answer: &Response) -> Id<Req> {
    assert_eq!(answer.headers()["request-id"], answer.headers()["x-request-id"]);
    answer.headers()["request-id"].to_str().unwrap().parse().unwrap()
}

/// Reads an answer until its text has this word.
pub async fn read_until(answer: &mut Response, word: &str) -> String {
    let mut text = String::new();
    while !text.contains(word) {
        let piece = tokio::time::timeout(PATIENCE, answer.chunk()).await;
        let piece = piece.unwrap_or_else(|_| panic!("no {word} in {text}")).unwrap();
        text.push_str(&String::from_utf8_lossy(&piece.unwrap_or_else(|| panic!("{text} ended without {word}"))));
    }
    text
}

/// An answer of the model API, read to its end.
#[derive(Clone, Debug)]
pub struct Told {
    pub id: Option<Id<Req>>,
    pub status: u16,
    pub headers: HeaderMap,
    pub text: String,
    /// The connection broke before the end.
    pub broken: bool,
}

impl Told {
    pub async fn read(mut answer: Response) -> Self {
        let (status, headers) = (answer.status().as_u16(), answer.headers().clone());
        let id = headers.contains_key("request-id").then(|| id_of(&answer));
        let mut bytes = Vec::new();
        let broken = loop {
            match answer.chunk().await {
                Ok(Some(chunk)) => bytes.extend_from_slice(&chunk),
                Ok(None) => break false,
                Err(_) => break true,
            }
        };
        Self { id, status, headers, text: String::from_utf8(bytes).unwrap(), broken }
    }

    #[track_caller]
    pub fn id(&self) -> Id<Req> {
        self.id.unwrap_or_else(|| panic!("{} without a number: {}", self.status, self.text))
    }

    #[track_caller]
    pub fn json(&self) -> Value {
        serde_json::from_str(&self.text).unwrap_or_else(|error| panic!("{error}: {}", self.text))
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).and_then(|value| value.to_str().ok())
    }

    /// The events of a stream: name and data.
    pub fn events(&self) -> Vec<(String, Value)> {
        let text = self.text.replace("\r\n", "\n");
        let read = |event: &str| {
            let of = |field: &str| event.lines().find_map(|line| line.strip_prefix(field)).map(str::trim);
            let data = of("data:")?;
            let data = serde_json::from_str(data).unwrap_or_else(|_| Value::String(data.to_owned()));
            Some((of("event:").unwrap_or_default().to_owned(), data))
        };
        text.split("\n\n").filter_map(read).collect()
    }

    /// Status and code of an error in either dialect.
    #[track_caller]
    pub fn refusal(&self) -> (u16, String) {
        let body = self.json();
        let code = body.pointer("/error/details/error_code").or_else(|| body.pointer("/error/code"));
        (self.status, code.and_then(Value::as_str).unwrap_or_else(|| panic!("no code in {body}")).to_owned())
    }

    #[track_caller]
    pub fn message(&self) -> String {
        self.json()["error"]["message"].as_str().unwrap().to_owned()
    }
}

/// The three formats, each with a small request for the model on sale.
pub fn messages(text: &str) -> Value {
    json!({"model": "small-1", "max_tokens": 100, "messages": [{"role": "user", "content": text}]})
}

pub fn chat(text: &str) -> Value {
    json!({"model": "small-1", "max_completion_tokens": 100, "messages": [{"role": "user", "content": text}]})
}

pub fn responses(text: &str) -> Value {
    json!({"model": "small-1", "max_output_tokens": 100, "input": text})
}

/// The same request with another field.
pub fn with(mut body: Value, field: &str, value: impl Into<Value>) -> Value {
    body[field] = value.into();
    body
}

pub fn streamed(body: Value) -> Value {
    with(body, "stream", true)
}
