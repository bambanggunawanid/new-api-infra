//! A stand-in for our server, written with the shared shapes, and the small things every test needs.
#![allow(dead_code, reason = "each test file uses a part of it")]

pub mod bench;
pub mod facts;
pub mod raw;
pub mod talk;

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::body::{Body, Bytes, to_bytes};
use axum::extract::{Request, State};
use axum::http::{HeaderMap, Method, StatusCode};
use axum::response::Response;
use blance_client::{Http, Limits, Pause, Program, Site};
use blance_common::{Origin, Secret, TestClock};
use blance_shapes::{ApiError, Code};
use futures_util::StreamExt;
use futures_util::future::BoxFuture;
use serde::Serialize;

/// A request as the server saw it.
#[derive(Clone, Debug)]
pub struct Seen {
    pub method: Method,
    pub path: String,
    pub query: String,
    pub headers: HeaderMap,
    pub body: Bytes,
}

impl Seen {
    pub fn header(&self, name: &str) -> &str {
        self.headers.get(name).map_or("", |v| v.to_str().unwrap())
    }

    pub fn form(&self) -> HashMap<String, String> {
        url::form_urlencoded::parse(&self.body).into_owned().collect()
    }

    pub fn json(&self) -> serde_json::Value {
        serde_json::from_slice(&self.body).unwrap()
    }
}

type Handler = Arc<dyn Fn(&Seen) -> Response + Send + Sync>;

#[derive(Default)]
struct Script {
    always: HashMap<String, Handler>,
    once: HashMap<String, VecDeque<Handler>>,
    seen: Vec<Seen>,
}

/// Answers what a test tells it to, and remembers what it was asked. It stops when it is dropped.
pub struct Stand {
    pub port: u16,
    script: Arc<Mutex<Script>>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Stand {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Stand {
    pub async fn new() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let script = Arc::new(Mutex::new(Script::default()));
        let router = Router::new().fallback(answer).with_state(script.clone());
        let task = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        let stand = Self { port, script, task };
        let info = facts::site_info(port);
        stand.on("GET /.well-known/blance.json", move |_| json(200, &info));
        stand
    }

    /// `on("GET /api/v1/me", …)`
    pub fn on(&self, what: &str, handler: impl Fn(&Seen) -> Response + Send + Sync + 'static) {
        self.script.lock().unwrap().always.insert(what.to_owned(), Arc::new(handler));
    }

    /// Comes before [`Stand::on`], once; several in their order.
    pub fn once(&self, what: &str, handler: impl Fn(&Seen) -> Response + Send + Sync + 'static) {
        self.script.lock().unwrap().once.entry(what.to_owned()).or_default().push_back(Arc::new(handler));
    }

    pub fn seen(&self, what: &str) -> Vec<Seen> {
        let all = self.script.lock().unwrap();
        all.seen.iter().filter(|s| format!("{} {}", s.method, s.path) == what).cloned().collect()
    }

    pub fn origin(&self) -> Origin {
        Origin::parse(&format!("http://localhost:{}", self.port)).unwrap()
    }

    pub fn api(&self) -> Origin {
        Origin::parse(&format!("http://127.0.0.1:{}", self.port)).unwrap()
    }

    pub async fn site(&self, http: &Http) -> Site {
        Site::find(http, &self.origin()).await.unwrap()
    }
}

async fn answer(State(script): State<Arc<Mutex<Script>>>, request: Request) -> Response {
    let (head, body) = request.into_parts();
    let body = to_bytes(body, usize::MAX).await.unwrap_or_default();
    let seen = Seen {
        method: head.method,
        path: head.uri.path().to_owned(),
        query: head.uri.query().unwrap_or_default().to_owned(),
        headers: head.headers,
        body,
    };
    let what = format!("{} {}", seen.method, seen.path);
    let handler = {
        let mut script = script.lock().unwrap();
        script.seen.push(seen.clone());
        let once = script.once.get_mut(&what).and_then(VecDeque::pop_front);
        once.or_else(|| script.always.get(&what).cloned())
    };
    match handler {
        Some(handler) => handler(&seen),
        None => error(&ApiError::new(Code::NotFound)),
    }
}

pub fn json<T: Serialize>(status: u16, value: &T) -> Response {
    text(status, "application/json", serde_json::to_string(value).unwrap())
}

pub fn text(status: u16, kind: &str, body: impl Into<Body>) -> Response {
    let status = StatusCode::from_u16(status).unwrap();
    Response::builder().status(status).header("content-type", kind).body(body.into()).unwrap()
}

/// An error of the account API, with its headers.
pub fn error(error: &ApiError) -> Response {
    let mut response = json(error.code.http(false), &error.body(None));
    if let Some(after) = error.retry_after {
        response.headers_mut().insert("retry-after", after.into());
    }
    if let Some(again) = error.should_retry {
        response.headers_mut().insert("x-should-retry", if again { "true" } else { "false" }.parse().unwrap());
    }
    response
}

/// A body that never ends.
pub fn endless(kind: &str, piece: &'static str) -> Response {
    let piece = Bytes::from(piece.repeat(65_536_usize.div_ceil(piece.len())));
    let pieces = futures_util::stream::repeat(piece).map(Ok::<_, std::io::Error>);
    text(200, kind, Body::from_stream(pieces))
}

/// These bytes, and then the connection breaks.
pub fn cut(kind: &str, body: impl Into<Bytes>) -> Response {
    let first = futures_util::stream::iter([Ok(body.into())]);
    // The break comes a moment later, so that the bytes before it have been sent.
    let then = futures_util::stream::once(async {
        tokio::time::sleep(Duration::from_millis(5)).await;
        Err(std::io::Error::other("cut"))
    });
    text(200, kind, Body::from_stream(first.chain(then)))
}

/// These bytes, and then silence.
pub fn hang(kind: &str, body: impl Into<Bytes>) -> Response {
    let first = futures_util::stream::iter([Ok::<Bytes, std::io::Error>(body.into())]);
    text(200, kind, Body::from_stream(first.chain(futures_util::stream::pending())))
}

/// Does not wait, and remembers how long it should have.
#[derive(Clone, Default)]
pub struct NoPause(pub Arc<Mutex<Vec<Duration>>>);

impl Pause for NoPause {
    fn wait(&self, time: Duration) -> BoxFuture<'static, ()> {
        self.0.lock().unwrap().push(time);
        Box::pin(tokio::task::yield_now())
    }
}

impl NoPause {
    pub fn taken(&self) -> Vec<Duration> {
        self.0.lock().unwrap().clone()
    }
}

/// Short enough for a test, long enough for a busy machine.
pub fn limits() -> Limits {
    Limits { receipt: Duration::from_millis(300), ..Limits::default() }
}

pub fn http_with(limits: Limits) -> (Http, NoPause, TestClock) {
    let (pause, clock) = (NoPause::default(), TestClock::default());
    let http = Http::builder(Program::Cli, "1.0.0")
        .limits(limits)
        .clock(Arc::new(clock.clone()))
        .pause(Arc::new(pause.clone()))
        .build()
        .unwrap();
    (http, pause, clock)
}

pub fn http() -> (Http, NoPause, TestClock) {
    http_with(limits())
}

pub fn secret(text: &str) -> Secret<String> {
    Secret::new(text.to_owned())
}

/// Sequences that would do something to a terminal, or hide text.
pub const EVIL: &str = "\u{1b}]0;title\u{7}\u{1b}[2J\u{1b}[31mbad\u{1b}[0m\r\nline\u{202e}\u{200b}\u{9b}5n\u{0}";

/// Nothing in a printed value can steer a terminal.
pub fn assert_safe(value: &impl std::fmt::Debug) {
    let shown = format!("{value:?}");
    // `Debug` writes control characters as escapes, so those are looked for.
    for bad in ["\\u{1b}", "\\r", "\\n", "\\u{202e}", "\\u{200b}", "\\u{9b}", "\\0", "\\u{7}", "\u{202e}", "\u{200b}"] {
        assert!(!shown.contains(bad), "{bad} is in {shown}");
    }
    assert!(shown.contains("bad"), "the harmless part is still there: {shown}");
}
