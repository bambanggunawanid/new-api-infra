use std::sync::Mutex;
use std::time::Duration;

use axum::body::Body;
use bytes::Bytes;
use futures_util::{StreamExt as _, stream};
use http::{HeaderValue, Response, StatusCode, header};
use serde_json::Value;

use super::{Gate, Lost, Reply, lock};

/// Something that goes wrong once, or until it is cleared, at a small service.
#[derive(Clone, Debug)]
pub enum Fault {
    /// Does nothing and answers with this status and body.
    Status(u16, String),
    /// Does its work and answers after this time.
    Slow(Duration),
    /// Does its work and answers when the test opens the gate.
    Hold(Gate),
    /// Does nothing, never answers and keeps the connection open.
    Hang,
    /// Does nothing and closes the connection without an answer.
    Close,
    /// Does its work, then closes the connection without an answer: the caller cannot know that it was done.
    LoseAnswer,
    /// Does its work and breaks the connection in the middle of the answer.
    CutShort,
    /// Answers 200 with a web page, as a proxy in between does.
    Page,
    /// Answers 302 with this address.
    Redirect(String),
}

/// An answer that is ready as a whole.
#[derive(Clone, Debug)]
pub(crate) struct Plain {
    pub(crate) status: u16,
    pub(crate) kind: &'static str,
    pub(crate) headers: Vec<(&'static str, String)>,
    pub(crate) body: Bytes,
}

pub(crate) fn json_answer(status: u16, body: &Value) -> Plain {
    Plain { status, kind: "application/json", headers: Vec::new(), body: body.to_string().into() }
}

pub(crate) fn text_answer(status: u16, kind: &'static str, body: impl Into<Bytes>) -> Plain {
    Plain { status, kind, headers: Vec::new(), body: body.into() }
}

impl Plain {
    pub(crate) fn header(mut self, name: &'static str, value: impl Into<String>) -> Self {
        self.headers.push((name, value.into()));
        self
    }

    fn head(&self) -> http::response::Builder {
        let mut head = Response::builder()
            .status(StatusCode::from_u16(self.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR))
            .header(header::CONTENT_TYPE, self.kind);
        for (name, value) in &self.headers {
            if let Ok(value) = HeaderValue::from_str(value) {
                head = head.header(*name, value);
            }
        }
        head
    }

    pub(crate) fn response(self) -> Response<Body> {
        self.head().body(Body::from(self.body)).unwrap_or_default()
    }

    /// Half of the answer, then the connection breaks.
    fn cut_short(self) -> Response<Body> {
        let half = self.body.slice(..self.body.len() / 2);
        let head = self.head().header(header::CONTENT_LENGTH, self.body.len());
        let pieces = stream::once(async { Ok(half) }).chain(stream::once(async {
            leave_first().await;
            Err(Lost)
        }));
        head.body(Body::from_stream(pieces)).unwrap_or_default()
    }
}

/// Gives the connection time to send what it already has, because breaking it throws the rest away.
pub(crate) async fn leave_first() {
    tokio::time::sleep(Duration::from_millis(10)).await;
}

/// The faults a test has ordered, by operation.
#[derive(Debug)]
pub(crate) struct Faults<K>(Mutex<Vec<Ordered<K>>>);

#[derive(Debug)]
struct Ordered<K> {
    at: K,
    fault: Fault,
    always: bool,
}

impl<K> Default for Faults<K> {
    fn default() -> Self {
        Self(Mutex::new(Vec::new()))
    }
}

impl<K: PartialEq> Faults<K> {
    /// The next call of `at` meets this fault. Several are met one after the other.
    pub(crate) fn once(&self, at: K, fault: Fault) {
        lock(&self.0).push(Ordered { at, fault, always: false });
    }

    /// Every call of `at` meets this fault until [`Faults::clear`].
    pub(crate) fn always(&self, at: K, fault: Fault) {
        lock(&self.0).push(Ordered { at, fault, always: true });
    }

    pub(crate) fn clear(&self) {
        lock(&self.0).clear();
    }

    fn take(&self, at: &K) -> Option<Fault> {
        let mut ordered = lock(&self.0);
        let place = ordered.iter().position(|o| o.at == *at)?;
        if ordered[place].always { Some(ordered[place].fault.clone()) } else { Some(ordered.remove(place).fault) }
    }

    /// Answers a call of `at`: does the work as the next fault allows.
    pub(crate) async fn run(&self, at: K, work: impl FnOnce() -> Plain) -> Reply {
        Ok(match self.take(&at) {
            None => work().response(),
            Some(Fault::Status(status, body)) => text_answer(status, "text/plain; charset=utf-8", body).response(),
            Some(Fault::Slow(time)) => {
                let done = work();
                tokio::time::sleep(time).await;
                done.response()
            }
            Some(Fault::Hold(gate)) => {
                let done = work();
                gate.pass().await;
                done.response()
            }
            Some(Fault::Hang) => std::future::pending().await,
            Some(Fault::Close) => return Err(Lost),
            Some(Fault::LoseAnswer) => {
                work();
                return Err(Lost);
            }
            Some(Fault::CutShort) => work().cut_short(),
            Some(Fault::Page) => {
                text_answer(200, "text/html; charset=UTF-8", "<!DOCTYPE html><title>Just a moment</title>").response()
            }
            Some(Fault::Redirect(to)) => text_answer(302, "text/html", "").header("location", to).response(),
        })
    }
}
