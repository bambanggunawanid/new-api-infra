//! Customers who never stop asking, as nginx sees them: from the address of cloudflared, over connections that are kept.
//!
//! No request is ever sent twice, so everything that a careless switch loses is counted.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use axum::body::Bytes;
use http_body_util::{BodyExt as _, Full};
use hyper::Request;
use hyper_util::client::legacy::Client;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::rt::{TokioExecutor, TokioTimer};

use crate::Failure;

const SITE: &str = "http://edge-proxy";
/// The hosts of the two doors; the real server looks at them.
const API: &str = "api.shop.test";
const WEB: &str = "shop.test";
/// Go's client, and so cloudflared, keeps an idle connection for this long.
const IDLE: Duration = Duration::from_secs(90);

type Http = Client<HttpConnector, Full<Bytes>>;

/// What the customers ask for.
#[derive(Clone)]
struct Wish {
    /// `LIVE_KEY`: a key of the real server, which then gets real questions to a model. Without it, the stand-in is asked.
    key: Option<Arc<str>>,
    /// `LIVE_PAGE`: a page of the website, for a server that has no model to ask.
    page: Option<Arc<str>>,
    /// `LIVE_STREAM`: how many seconds one streamed answer lasts.
    stream: u64,
}

impl Wish {
    fn ask(&self, nonce: String) -> hyper::http::Result<Request<Full<Bytes>>> {
        match (&self.page, &self.key) {
            (Some(page), _) => Request::get(format!("{SITE}:8080{page}")).header("host", WEB).body(Full::default()),
            (None, None) => Request::post(format!("{SITE}/v1/do")).body(Full::from(nonce)),
            (None, Some(key)) => Self::question(key, false, 0),
        }
    }

    fn listen(&self) -> hyper::http::Result<Request<Full<Bytes>>> {
        match &self.key {
            None => Request::get(format!("{SITE}/v1/stream?n={}&ms=100", self.stream * 10)).body(Full::default()),
            Some(key) => Self::question(key, true, self.stream * 10),
        }
    }

    fn question(key: &str, stream: bool, events: u64) -> hyper::http::Result<Request<Full<Bytes>>> {
        let body = serde_json::json!({
            "model": "small-1", "max_tokens": 1000, "stream": stream,
            "messages": [{ "role": "user", "content": events.to_string() }]
        });
        Request::post(format!("{SITE}/v1/messages"))
            .header("x-api-key", key)
            .header("anthropic-version", "2023-06-01")
            .header("content-type", "application/json")
            .body(Full::from(body.to_string()))
    }
}

#[derive(Debug, Default, serde::Serialize)]
struct Count {
    good: u64,
    bad: u64,
    by_slot: BTreeMap<String, u64>,
    /// Second since the start, what happened, how often.
    failures: BTreeMap<String, u64>,
    streams_whole: u64,
    streams_cut: u64,
    longest_gap_ms: u128,
    /// The longest answer, and the longest time in which nobody got one.
    slowest_ms: u128,
    silence_ms: u128,
    #[serde(skip)]
    last_good: Option<Instant>,
}

impl Count {
    fn fail(&mut self, begin: Instant, what: &str) {
        self.bad += 1;
        let what = format!("{:>4} s: {}", begin.elapsed().as_secs(), what.chars().take(120).collect::<String>());
        if self.failures.len() < 200 || self.failures.contains_key(&what) {
            *self.failures.entry(what).or_default() += 1;
        }
    }

    fn good(&mut self, slot: String, asked: Instant) {
        self.good += 1;
        *self.by_slot.entry(slot).or_default() += 1;
        self.slowest_ms = self.slowest_ms.max(asked.elapsed().as_millis());
        self.silence_ms = self.silence_ms.max(self.last_good.map_or(0, |at| at.elapsed().as_millis()));
        self.last_good = Some(Instant::now());
    }
}

/// Runs for so many seconds, or until somebody writes a line, and prints the result.
pub async fn run(workers: u64, streams: u64, seconds: u64) -> Result<(), Failure> {
    let begin = Instant::now();
    let said = |name: &str| std::env::var(name).ok().filter(|text| !text.is_empty()).map(Into::into);
    let wish = Wish {
        key: said("LIVE_KEY"),
        page: said("LIVE_PAGE"),
        stream: std::env::var("LIVE_STREAM").ok().and_then(|text| text.parse().ok()).unwrap_or(20),
    };
    let count = Arc::new(Mutex::new(Count::default()));
    let mut connector = HttpConnector::new();
    connector.set_nodelay(true);
    connector.set_connect_timeout(Some(Duration::from_secs(30)));
    let http: Http = Client::builder(TokioExecutor::new())
        .pool_timer(TokioTimer::new())
        .pool_idle_timeout(IDLE)
        .retry_canceled_requests(false)
        .build(connector);
    let (stop, stopped) = tokio::sync::watch::channel(false);
    let mut tasks = tokio::task::JoinSet::new();
    let first = crate::store::now();
    for worker in 0..workers {
        let (http, count, stopped, wish) = (http.clone(), count.clone(), stopped.clone(), wish.clone());
        tasks.spawn(async move {
            let mut n = 0_u64;
            while !*stopped.borrow() {
                n += 1;
                let asked = Instant::now();
                let result = ask(&http, &wish, worker, n, format!("{first}-{worker}-{n}")).await;
                if let Ok(mut count) = count.lock() {
                    match result {
                        Ok(slot) => count.good(slot, asked),
                        Err(error) => count.fail(begin, &error.to_string()),
                    }
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        });
    }
    for number in 0..streams {
        let (http, count, stopped, wish) = (http.clone(), count.clone(), stopped.clone(), wish.clone());
        tasks.spawn(async move {
            // Not all at the same moment.
            tokio::time::sleep(Duration::from_millis(number * wish.stream * 1000 / streams.max(1))).await;
            while !*stopped.borrow() {
                let result = listen(&http, &wish, number).await;
                if let Ok(mut count) = count.lock() {
                    match result {
                        Ok(gap) => {
                            count.streams_whole += 1;
                            count.longest_gap_ms = count.longest_gap_ms.max(gap);
                        }
                        Err(error) => {
                            count.streams_cut += 1;
                            count.fail(begin, &format!("stream: {error}"));
                            count.bad -= 1;
                        }
                    }
                }
            }
        });
    }
    let (heard, word) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || {
        // Without somebody at the other end there is nothing to wait for but the time.
        if std::io::stdin().read_line(&mut String::new()).unwrap_or(0) == 0 {
            std::thread::park();
        }
        let _ = heard.send(());
    });
    let _ = tokio::time::timeout(Duration::from_secs(seconds), word).await;
    stop.send_replace(true);
    while tasks.join_next().await.is_some() {}
    let count = count.lock().map_err(|_| "a worker failed")?;
    println!("{}", serde_json::to_string(&*count)?);
    Ok(())
}

async fn ask(http: &Http, wish: &Wish, worker: u64, n: u64, nonce: String) -> Result<String, Failure> {
    // Every request from another network, or the limits of nginx would answer.
    let from = format!("10.{worker}.{}.{}", n / 250 % 250, n % 250);
    let request = from_customer(wish.ask(nonce)?, &from)?;
    let answer = tokio::time::timeout(Duration::from_secs(60), http.request(request))
        .await
        .map_err(|_| "no answer in 60 s")?
        .map_err(|error| whole(&error))?;
    let status = answer.status();
    let body = answer.into_body().collect().await?.to_bytes();
    let text = String::from_utf8_lossy(&body).into_owned();
    let text =
        if (wish.key.is_some() || wish.page.is_some()) && status.is_success() { "real".to_owned() } else { text };
    if status.is_success() { Ok(text) } else { Err(format!("{status} {text}").into()) }
}

/// An error with everything behind it. Whether the request had been sent, or the connection was closed before, decides if
/// the tunnel could have sent it again without harm.
fn whole(error: &dyn std::error::Error) -> String {
    let mut text = error.to_string();
    let mut next = error.source();
    while let Some(cause) = next {
        text.push_str(&format!(": {cause}"));
        next = cause.source();
    }
    text
}

/// What Cloudflare adds.
fn from_customer(mut request: Request<Full<Bytes>>, address: &str) -> Result<Request<Full<Bytes>>, Failure> {
    let headers = request.headers_mut();
    headers.entry("host").or_insert(API.parse()?);
    headers.insert("cf-connecting-ip", address.parse()?);
    headers.insert("cf-ipcountry", "ID".parse()?);
    Ok(request)
}

/// Returns the longest silence.
async fn listen(http: &Http, wish: &Wish, number: u64) -> Result<u128, Failure> {
    let request = from_customer(wish.listen()?, &format!("10.200.0.{number}"))?;
    let answer = match http.request(request).await {
        Ok(answer) if answer.status().is_success() => answer,
        other => {
            // Do not run in circles while nobody answers.
            tokio::time::sleep(Duration::from_secs(1)).await;
            return Err(format!("{:?}", other.map(|answer| answer.status())).into());
        }
    };
    let mut body = answer.into_body();
    let (mut text, mut last, mut gap) = (String::new(), Instant::now(), 0);
    while let Some(frame) = body.frame().await {
        if let Ok(data) = frame?.into_data() {
            text.push_str(&String::from_utf8_lossy(&data));
            gap = gap.max(last.elapsed().as_millis());
            last = Instant::now();
        }
    }
    if text.contains("[DONE]") || text.contains("event: message_stop") {
        Ok(gap)
    } else {
        Err(format!("ended after {} events", text.matches("data:").count()).into())
    }
}
