//! Stands between two programs and writes down what they say to each other, byte by byte.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use axum::Router;
use axum::body::{Body, Bytes, HttpBody as _, to_bytes};
use axum::extract::{Request, State};
use axum::response::{IntoResponse as _, Response};
use blance_testkit::{Server, serve};
use futures_util::StreamExt as _;
use http::{HeaderMap, Method, StatusCode, Uri};
use hyper_util::client::legacy::Client;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::rt::TokioExecutor;
use serde_json::Value;

/// More than any request of a test.
const MOST: usize = 128 << 20;

/// One request and what came back.
#[derive(Clone, Debug)]
pub struct Exchange {
    pub method: Method,
    /// With the query.
    pub path: String,
    pub headers: HeaderMap,
    pub body: Bytes,
    pub at: Instant,
    /// `None`: the one who asked left before anything came.
    pub status: Option<StatusCode>,
    pub answer_headers: HeaderMap,
    /// As far as it came.
    pub answer: Vec<u8>,
    /// The answer came to its end.
    pub is_whole: bool,
}

impl Exchange {
    /// The path without the query.
    pub fn bare_path(&self) -> &str {
        self.path.split('?').next().unwrap_or_default()
    }

    /// The body as JSON; `null` when it is none.
    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or_default()
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).and_then(|value| value.to_str().ok())
    }

    pub fn answer_text(&self) -> String {
        String::from_utf8_lossy(&self.answer).into_owned()
    }
}

#[derive(Default)]
struct Log {
    /// How many were forgotten: the numbers go on.
    before: usize,
    list: Vec<Exchange>,
}

type Seen = Arc<Mutex<Log>>;

/// A proxy that changes nothing. Ask it for its address first and tell it later where to go.
pub struct Tap {
    server: Server,
    way: Way,
}

#[derive(Clone)]
struct Way {
    to: Arc<Mutex<String>>,
    /// Bodies of requests stop after their first byte.
    is_stuck: Arc<AtomicBool>,
    seen: Seen,
    client: Client<HttpConnector, Body>,
}

fn lock<T>(what: &Mutex<T>) -> MutexGuard<'_, T> {
    what.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Tap {
    pub async fn start() -> Self {
        let client = Client::builder(TokioExecutor::new()).build(HttpConnector::new());
        let way = Way { to: Arc::default(), is_stuck: Arc::default(), seen: Seen::default(), client };
        Self { server: serve(Router::new().fallback(pass).with_state(way.clone())).await, way }
    }

    /// `http://127.0.0.1:<port>`
    pub fn url(&self) -> String {
        self.server.url()
    }

    /// Everything goes to this address from now on, for example `http://127.0.0.1:8080`.
    pub fn point_to(&self, url: &str) {
        url.trim_end_matches('/').clone_into(&mut lock(&self.way.to));
    }

    /// From now on only the first byte of each body goes on, as over a line that has died, until this is called with
    /// `false`. What is stuck then stays so.
    pub fn stick(&self, is_stuck: bool) {
        self.way.is_stuck.store(is_stuck, Ordering::Relaxed);
    }

    /// Everything so far, oldest first.
    pub fn seen(&self) -> Vec<Exchange> {
        lock(&self.way.seen).list.clone()
    }

    /// What was said to this path, which has no query.
    pub fn seen_at(&self, path: &str) -> Vec<Exchange> {
        self.seen().into_iter().filter(|one| one.bare_path() == path).collect()
    }

    /// Forgets what was said, so that a test can count from here.
    pub fn forget(&self) {
        let mut log = lock(&self.way.seen);
        log.before += log.list.len();
        log.list.clear();
    }
}

async fn pass(State(way): State<Way>, request: Request) -> Response {
    let (mut head, body) = request.into_parts();
    let body = to_bytes(body, MOST).await.unwrap_or_default();
    let path = head.uri.path_and_query().map_or("/", |path| path.as_str()).to_owned();
    head.uri = Uri::try_from(format!("{}{path}", lock(&way.to))).unwrap();
    // The number is taken before anybody waits, so that the order is the one of the questions.
    let at = {
        let mut seen = lock(&way.seen);
        seen.list.push(Exchange {
            method: head.method.clone(),
            path,
            headers: head.headers.clone(),
            body: body.clone(),
            at: Instant::now(),
            status: None,
            answer_headers: HeaderMap::new(),
            answer: Vec::new(),
            is_whole: false,
        });
        seen.before + seen.list.len() - 1
    };
    let body = if way.is_stuck.load(Ordering::Relaxed) && !body.is_empty() {
        let first = futures_util::stream::iter([Ok::<_, std::io::Error>(body.slice(..1))]);
        Body::from_stream(first.chain(futures_util::stream::pending()))
    } else {
        Body::from(body)
    };
    let Ok(response) = way.client.request(Request::from_parts(head, body)).await else {
        return (StatusCode::BAD_GATEWAY, "Nobody is behind the tap.").into_response();
    };
    let note = Note { seen: way.seen, at };
    note.change(|one| {
        one.status = Some(response.status());
        one.answer_headers = response.headers().clone();
    });
    let (head, body) = response.into_parts();
    let is_empty = body.is_end_stream();
    note.change(|one| one.is_whole = is_empty);
    let stream = futures_util::stream::unfold((Body::new(body), note), |(mut body, note)| async move {
        let frame = std::future::poll_fn(|cx| std::pin::Pin::new(&mut body).poll_frame(cx)).await;
        let Some(frame) = frame else {
            note.change(|one| one.is_whole = true);
            return None;
        };
        let bytes = frame.map(|frame| frame.into_data().unwrap_or_default());
        if let Ok(bytes) = &bytes {
            note.change(|one| {
                one.answer.extend_from_slice(bytes);
                // Whoever knows the length may stop asking before the end is reported.
                let length = one.answer_headers.get("content-length").and_then(|v| v.to_str().ok()?.parse().ok());
                one.is_whole = length == Some(one.answer.len());
            });
        }
        Some((bytes, (body, note)))
    });
    let body = if is_empty { Body::empty() } else { Body::from_stream(stream) };
    Response::from_parts(head, body)
}

/// The place of one exchange in the list. After [`Tap::forget`] it is gone.
struct Note {
    seen: Seen,
    at: usize,
}

impl Note {
    fn change(&self, change: impl FnOnce(&mut Exchange)) {
        let mut log = lock(&self.seen);
        if let Some(at) = self.at.checked_sub(log.before)
            && let Some(one) = log.list.get_mut(at)
        {
            change(one);
        }
    }
}
