use std::collections::VecDeque;
use std::fmt;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bytes::Bytes;
use http::{HeaderMap, Method, StatusCode, Version};
use serde_json::Value;
use tokio::sync::watch;
use tokio::time::Instant;

use super::{PATIENCE, lock};

/// Older calls are forgotten beyond this many calls or bytes, so a load test does not fill the memory.
const MOST_CALLS: usize = 10_000;
const MOST_BYTES: usize = 512 << 20;

/// How an exchange stands or ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    /// The answer is still being prepared or sent.
    Running,
    /// The whole answer was handed to the connection.
    Complete,
    /// The stand-in broke the answer off, as its script says.
    Broken,
    /// The client went away before it had the whole answer.
    ClientLeft,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Progress {
    status: Option<StatusCode>,
    sent: u64,
    end: End,
    ended_at: Option<Instant>,
}

/// One request that a stand-in received, and what became of it.
#[derive(Clone)]
pub struct Call {
    /// Counts from 0 in the order of arrival.
    pub number: usize,
    /// Which connection it came on. Counts from 0.
    pub connection: usize,
    /// `POST`
    pub method: Method,
    /// Without the query. Secrets that a service puts into its addresses are replaced.
    pub path: String,
    /// What stands behind the question mark, as sent.
    pub query: String,
    /// HTTP/1.1 or HTTP/2.
    pub version: Version,
    /// All headers, as sent.
    pub headers: HeaderMap,
    /// The body, byte for byte.
    pub body: Bytes,
    /// When the last byte of the request had arrived.
    pub at: Instant,
    pub(crate) progress: Arc<watch::Sender<Progress>>,
}

impl Call {
    pub(crate) fn new(connection: usize, head: &http::request::Parts, body: Bytes) -> Self {
        let start = Progress { status: None, sent: 0, end: End::Running, ended_at: None };
        Self {
            number: 0,
            connection,
            method: head.method.clone(),
            path: head.uri.path().to_owned(),
            query: head.uri.query().unwrap_or_default().to_owned(),
            version: head.version,
            headers: head.headers.clone(),
            body,
            at: Instant::now(),
            progress: Arc::new(watch::Sender::new(start)),
        }
    }

    /// A header as text; several of the same name are joined with a comma.
    pub fn header(&self, name: &str) -> Option<String> {
        let all: Vec<String> =
            self.headers.get_all(name).iter().map(|v| String::from_utf8_lossy(v.as_bytes()).into_owned()).collect();
        (!all.is_empty()).then(|| all.join(", "))
    }

    /// The body as text.
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    /// The body as JSON; `null` when it is none.
    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or_default()
    }

    /// The fields of a form body, in order.
    pub fn form(&self) -> Vec<(String, String)> {
        url::form_urlencoded::parse(&self.body).into_owned().collect()
    }

    /// The value of a field in the query.
    pub fn query_value(&self, name: &str) -> Option<String> {
        url::form_urlencoded::parse(self.query.as_bytes()).find(|(key, _)| key == name).map(|(_, v)| v.into_owned())
    }

    /// The status that was answered, once it was.
    pub fn status(&self) -> Option<u16> {
        self.progress.borrow().status.map(|status| status.as_u16())
    }

    /// Bytes of the answer handed to the connection so far.
    pub fn bytes_sent(&self) -> u64 {
        self.progress.borrow().sent
    }

    /// How the exchange stands now.
    pub fn end(&self) -> End {
        self.progress.borrow().end
    }

    /// When the exchange ended.
    pub fn ended_at(&self) -> Option<Instant> {
        self.progress.borrow().ended_at
    }

    /// Waits until the exchange has ended and says how. Ends the test when it does not within ten seconds.
    pub async fn ended(&self) -> End {
        self.ended_within(PATIENCE).await
    }

    /// Like [`Call::ended`] with another limit.
    pub async fn ended_within(&self, limit: Duration) -> End {
        let mut progress = self.progress.subscribe();
        match tokio::time::timeout(limit, progress.wait_for(|p| p.end != End::Running)).await {
            Ok(Ok(progress)) => progress.end,
            _ => panic!("{self:?} did not end within {limit:?}"),
        }
    }

    pub(crate) fn answered(&self, status: StatusCode) {
        self.progress.send_modify(|p| p.status = Some(status));
    }

    pub(crate) fn sent(&self, bytes: usize) {
        self.progress.send_modify(|p| p.sent += u64::try_from(bytes).unwrap_or(u64::MAX));
    }

    /// The first end counts.
    pub(crate) fn finish(&self, end: End) {
        self.progress.send_if_modified(|p| {
            let first = p.end == End::Running;
            if first {
                p.end = end;
                p.ended_at = Some(Instant::now());
            }
            first
        });
    }
}

impl fmt::Debug for Call {
    /// Without headers and body: they can hold keys.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "#{} {} {} ({} bytes, {:?})", self.number, self.method, self.path, self.body.len(), self.end())
    }
}

/// The calls a stand-in has received.
#[derive(Debug, Default)]
pub(crate) struct Log {
    calls: Mutex<Kept>,
    count: watch::Sender<usize>,
}

#[derive(Debug, Default)]
struct Kept {
    calls: VecDeque<Call>,
    bytes: usize,
    next: usize,
}

impl Log {
    /// Numbers a call and keeps it.
    pub(crate) fn add(&self, mut call: Call) -> Call {
        let mut kept = lock(&self.calls);
        call.number = kept.next;
        kept.next += 1;
        kept.bytes += call.body.len();
        kept.calls.push_back(call.clone());
        while kept.calls.len() > MOST_CALLS || (kept.bytes > MOST_BYTES && kept.calls.len() > 1) {
            let gone = kept.calls.pop_front().map_or(0, |old| old.body.len());
            kept.bytes -= gone;
        }
        let count = kept.next;
        drop(kept);
        self.count.send_replace(count);
        call
    }

    pub(crate) fn all(&self) -> Vec<Call> {
        lock(&self.calls).calls.iter().cloned().collect()
    }

    pub(crate) fn forget(&self) {
        let mut kept = lock(&self.calls);
        kept.calls.clear();
        kept.bytes = 0;
    }

    /// Waits until `pick` finds something in what was received.
    pub(crate) async fn wait<T>(&self, wanted: &str, pick: impl Fn(&[Call]) -> Option<T>) -> T {
        let mut count = self.count.subscribe();
        let look = async {
            loop {
                count.borrow_and_update();
                if let Some(found) = pick(&self.all()) {
                    return found;
                }
                // The sender lives in `self`, so this cannot fail.
                let _ = count.changed().await;
            }
        };
        match tokio::time::timeout(PATIENCE, look).await {
            Ok(found) => found,
            Err(_) => panic!("{wanted} did not arrive within {PATIENCE:?}; received: {:?}", self.all()),
        }
    }
}
