//! Many customers with a watch.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use bytes::Bytes;
use http::{Request, header};
use http_body_util::{BodyExt as _, Full};
use hyper::client::conn::http1::{SendRequest, handshake};
use hyper_util::rt::TokioIo;
use serde_json::json;
use tokio::net::TcpStream;

use crate::provider::stamp;

/// What the customers do.
#[derive(Clone, Default)]
pub struct Load {
    /// `127.0.0.1:1234`
    pub door: String,
    pub key: String,
    pub model: &'static str,
    pub clients: usize,
    /// Requests a second of all together. Then latency counts from the moment a request was due, so a slow server cannot
    /// hide its queue. Without it everybody asks again as soon as an answer is complete.
    pub rate: Option<u32>,
    /// Until so much time is over, or so many requests were sent.
    pub seconds: u64,
    pub count: Option<usize>,
    pub events: usize,
    /// Every third one, for example, hangs up in the middle.
    pub leave_every: Option<usize>,
}

/// What they have seen, in microseconds.
#[derive(Default)]
pub struct Result {
    first: Vec<f64>,
    event: Vec<f64>,
    whole: Vec<f64>,
    pub finished: usize,
    pub left: usize,
    pub seconds: f64,
    pub failed: Option<String>,
}

fn at(values: &mut [f64], share: f64) -> f64 {
    values.sort_by(f64::total_cmp);
    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "a place in a list")]
    let place = (values.len() as f64 * share) as usize;
    values.get(place.min(values.len().saturating_sub(1))).copied().unwrap_or(0.0) / 1_000.0
}

impl Result {
    pub fn add(&mut self, other: Self) {
        self.first.extend(other.first);
        self.event.extend(other.event);
        self.whole.extend(other.whole);
        self.finished += other.finished;
        self.left += other.left;
        self.seconds += other.seconds;
        self.failed = self.failed.take().or(other.failed);
    }

    fn places(&mut self) -> [f64; 8] {
        let (first, event, whole) = (&mut self.first, &mut self.event, &mut self.whole);
        let [a, b, c] = [0.5, 0.95, 0.99].map(|share| at(first, share));
        let [d, e, f] = [0.5, 0.95, 0.99].map(|share| at(event, share));
        [a, b, c, d, e, f, at(whole, 0.5), at(whole, 0.99)]
    }

    pub fn paced(&mut self) -> String {
        assert!(self.failed.is_none(), "{:?}", self.failed);
        row(self.places())
    }

    pub fn above(&mut self, other: &mut Self) -> String {
        let (mine, theirs) = (self.places(), other.places());
        row(std::array::from_fn(|place| mine[place] - theirs[place]))
    }

    pub fn first_byte(&mut self) -> String {
        assert!(self.failed.is_none(), "{:?}", self.failed);
        format!("{:.2} / {:.2} ms", at(&mut self.first, 0.5), at(&mut self.first, 0.99))
    }
}

fn row([a, b, c, d, e, f, g, h]: [f64; 8]) -> String {
    let first = format!("{a:.2} / {b:.2} / {c:.2}");
    let event = format!("{d:.2} / {e:.2} / {f:.2}");
    format!("{first:>25} {event:>25} {:>17}", format!("{g:.1} / {h:.1}"))
}

type Line = SendRequest<Full<Bytes>>;

async fn dial(door: &str) -> std::io::Result<Line> {
    let socket = TcpStream::connect(door).await?;
    socket.set_nodelay(true)?;
    let (line, driver) = handshake(TokioIo::new(socket)).await.map_err(std::io::Error::other)?;
    tokio::spawn(driver);
    Ok(line)
}

fn request(load: &Load, body: Bytes) -> Request<Full<Bytes>> {
    Request::post("/v1/messages")
        .header(header::HOST, &load.door)
        .header(header::CONTENT_TYPE, "application/json")
        .header("anthropic-version", "2023-06-01")
        .header("x-api-key", &load.key)
        .body(Full::new(body))
        .unwrap()
}

fn question(load: &Load, limit: usize) -> Bytes {
    let messages = json!([{"role": "user", "content": "word ".repeat(200)}]);
    let body = json!({"model": load.model, "max_tokens": limit, "stream": true, "messages": messages});
    body.to_string().into()
}

/// Asks for a very long answer and never reads it. The customer is gone when this is dropped.
pub async fn never_reads(load: Load) -> impl Sized {
    let mut line = dial(&load.door).await.unwrap();
    // The head is read, or nothing of the answer would be on its way.
    line.send_request(request(&load, question(&load, 100_000))).await.unwrap()
}

/// One request. `Ok(false)`: the customer has left.
async fn ask(
    load: &Load,
    line: &mut Line,
    body: Bytes,
    due: Instant,
    leaves: bool,
    seen: &mut Result,
) -> std::result::Result<bool, String> {
    let mut answer = line.send_request(request(load, body)).await.map_err(|error| error.to_string())?;
    if !answer.status().is_success() {
        let status = answer.status();
        let text = answer.collect().await.map_err(|error| error.to_string())?.to_bytes();
        return Err(format!("{status}: {}", String::from_utf8_lossy(&text)));
    }
    let (mut is_first, mut is_whole, mut events) = (true, false, 0);
    while let Some(frame) = answer.body_mut().frame().await {
        let frame = frame.map_err(|error| error.to_string())?;
        let Some(piece) = frame.data_ref() else { continue };
        let now = stamp();
        if std::mem::take(&mut is_first) {
            seen.first.push(due.elapsed().as_secs_f64() * 1e6);
        }
        for at in memchr::memmem::find_iter(piece, b"content_block_delta\ndata") {
            events += 1;
            // The provider writes into every event when it handed it over: `@123456@`
            let mut parts = piece[at..].splitn(3, |b| *b == b'@');
            let sent = parts.nth(1).and_then(|text| std::str::from_utf8(text).ok()?.parse::<u64>().ok());
            if let Some(sent) = sent {
                seen.event.push(now.saturating_sub(sent) as f64 / 1_000.0);
            }
        }
        is_whole |= memchr::memmem::find(piece, b"message_stop").is_some();
        if leaves && events >= load.events / 2 {
            return Ok(false);
        }
    }
    if !is_whole {
        return Err(format!("an answer ended after {events} events"));
    }
    seen.whole.push(due.elapsed().as_secs_f64() * 1e6);
    Ok(true)
}

/// Lets them all work.
pub async fn run(load: Load) -> Result {
    let body = question(&load, load.events);
    let (load, numbers) = (Arc::new(load), Arc::new(AtomicUsize::new(0)));
    let began = Instant::now();
    let work: Vec<_> = (0..load.clients)
        .map(|_| {
            let (load, body, numbers) = (load.clone(), body.clone(), numbers.clone());
            tokio::spawn(async move {
                let (mut seen, mut line) = (Result::default(), None);
                loop {
                    let number = numbers.fetch_add(1, Ordering::Relaxed);
                    let due =
                        load.rate.map(|rate| began + Duration::from_secs(1) * u32::try_from(number).unwrap() / rate);
                    let is_over = load.count.is_some_and(|count| number >= count)
                        || (load.count.is_none()
                            && due.unwrap_or_else(Instant::now) >= began + Duration::from_secs(load.seconds));
                    if is_over || seen.failed.is_some() {
                        break;
                    }
                    if let Some(due) = due {
                        tokio::time::sleep_until(due.into()).await;
                    }
                    let mut open = match line.take() {
                        Some(open) => open,
                        None => dial(&load.door).await.unwrap(),
                    };
                    if open.ready().await.is_err() {
                        open = dial(&load.door).await.unwrap();
                    }
                    let leaves = load.leave_every.is_some_and(|every| number % every == 0);
                    match ask(&load, &mut open, body.clone(), due.unwrap_or_else(Instant::now), leaves, &mut seen).await
                    {
                        Ok(true) => (seen.finished, line) = (seen.finished + 1, Some(open)),
                        Ok(false) => seen.left += 1,
                        Err(error) => seen.failed = Some(error),
                    }
                }
                seen
            })
        })
        .collect();
    let mut all = Result::default();
    for one in work {
        all.add(one.await.unwrap());
    }
    all.seconds = began.elapsed().as_secs_f64();
    all
}
