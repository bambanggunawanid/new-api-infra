//! What the container asks its own server (80-server.md 7). It talks to the listeners themselves, as the proxies do, and says
//! what they would say. No certificates, no other program.

use std::net::SocketAddr;
use std::time::Duration;

use anyhow::{Context as _, bail};
use blance_common::{Env, Origin};
use bytes::Bytes;
use http::{Request, StatusCode, header};
use http_body_util::{BodyExt as _, Full, Limited};
use hyper::body::Incoming;
use hyper::client::conn::http1;
use hyper_util::rt::TokioIo;
use serde::Serialize;
use serde_json::{Value, json};
use tokio::net::TcpStream;
use tokio::time::{Instant, timeout};

/// So much of a body is shown.
const SHOWN: usize = 64 * 1024;

/// Which door is asked.
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum Door {
    Api,
    Web,
    Ops,
}

/// The running server of this container.
pub struct Asker {
    public: SocketAddr,
    ops: Option<SocketAddr>,
    hosts: Option<[String; 3]>,
}

impl Asker {
    /// For everything.
    pub fn new(env: &Env) -> anyhow::Result<Self> {
        let mut read = env.reader();
        let mut host = |name| read.need::<Origin>(name).map(|origin| origin.authority()).unwrap_or_default();
        let hosts = [host("API_URL"), host("SITE_URL"), host("OPS_URL")];
        let ops = env.reader().need::<SocketAddr>("BLANCE_OPS_BIND");
        Ok(Self { hosts: Some(hosts), ops, ..Self::outside(env)? })
    }

    /// Only for [`Asker::health`], which must work without the settings file.
    pub fn outside(env: &Env) -> anyhow::Result<Self> {
        let public = env.reader().need("BLANCE_PUBLIC_BIND");
        Ok(Self { public: public.context("BLANCE_PUBLIC_BIND is missing or wrong")?, ops: None, hosts: None })
    }

    async fn ask(
        &self,
        door: Door,
        request: http::request::Builder,
        body: Bytes,
    ) -> anyhow::Result<http::Response<Incoming>> {
        let hosts = self.hosts.as_ref().context("The addresses of the doors are not known")?;
        let (at, host, name) = match door {
            Door::Api => (Some(self.public), &hosts[0], "api"),
            Door::Web => (Some(self.public), &hosts[1], "web"),
            Door::Ops => (self.ops, &hosts[2], "ops"),
        };
        let at = at.context("BLANCE_OPS_BIND is missing or wrong")?;
        let request = request
            .header(header::HOST, host)
            .header("x-blance-door", name)
            .header("x-real-ip", "127.0.0.1")
            .header(header::USER_AGENT, "blance-probe")
            .body(Full::new(body))?;
        send(at, request).await
    }

    /// Whether the server answers at all: what Docker asks every few seconds.
    pub async fn health(&self) -> anyhow::Result<()> {
        let request = Request::get("/healthz").header(header::HOST, "health").body(Full::default())?;
        let answer = timeout(Duration::from_secs(3), send(self.public, request))
            .await
            .context("The server did not answer")??;
        if answer.status() == StatusCode::OK { Ok(()) } else { bail!("The server answered {}", answer.status()) }
    }

    /// One page or answer, as `{"status":…,"headers":{…},"body":"…"}`.
    pub async fn get(&self, door: Door, path: &str) -> anyhow::Result<Value> {
        let answer = timeout(Duration::from_secs(20), self.ask(door, Request::get(path), Bytes::new()));
        let answer = answer.await.context("The server did not answer in time")??;
        let (status, headers) = (answer.status().as_u16(), headers(&answer));
        let body = read_some(answer.into_body()).await?;
        Ok(json!({"status": status, "headers": headers, "body": String::from_utf8_lossy(&body)}))
    }

    /// One short streamed answer of a real model, with the key and the model that the deploy hands over.
    pub async fn stream(&self, key: &str, model: &str) -> anyhow::Result<Streamed> {
        let body = json!({
            "model": model,
            "max_tokens": 64,
            "stream": true,
            "messages": [{"role": "user", "content": "Count from 1 to 12, one number a line."}],
        });
        let request = Request::post("/v1/messages")
            .header(header::CONTENT_TYPE, "application/json")
            .header("anthropic-version", "2023-06-01")
            .header("x-api-key", key);
        let answer = timeout(Duration::from_secs(60), self.ask(Door::Api, request, body.to_string().into()));
        let answer = answer.await.context("The first byte of the answer did not come within a minute")??;
        let status = answer.status().as_u16();
        if status != 200 {
            let body = read_some(answer.into_body()).await?;
            return Ok(Streamed { status, message: message_of(&body), ..Streamed::default() });
        }
        Ok(Streamed { status, ..watch(answer.into_body()).await })
    }
}

async fn send(at: SocketAddr, request: Request<Full<Bytes>>) -> anyhow::Result<http::Response<Incoming>> {
    // The connection must come from the address of the door: that is how the door knows its own program.
    let socket = if at.is_ipv4() { tokio::net::TcpSocket::new_v4()? } else { tokio::net::TcpSocket::new_v6()? };
    socket.bind(SocketAddr::new(at.ip(), 0))?;
    let tcp: TcpStream = socket.connect(at).await.with_context(|| format!("Nothing answers at {at}"))?;
    let (mut sender, connection) = http1::handshake(TokioIo::new(tcp)).await?;
    // It ends with the answer, and the command ends soon after it.
    tokio::spawn(connection);
    Ok(sender.send_request(request).await?)
}

fn headers(answer: &http::Response<Incoming>) -> Value {
    let pairs = answer.headers().iter().map(|(name, value)| {
        let value = String::from_utf8_lossy(value.as_bytes()).into_owned();
        (name.as_str().to_owned(), Value::String(value))
    });
    Value::Object(pairs.collect())
}

async fn read_some(mut body: Incoming) -> anyhow::Result<Vec<u8>> {
    let mut out = Vec::new();
    while out.len() < SHOWN
        && let Some(frame) = timeout(Duration::from_secs(20), body.frame()).await.context("The answer stopped")?
    {
        if let Ok(data) = frame?.into_data() {
            out.extend_from_slice(&data[..data.len().min(SHOWN - out.len())]);
        }
    }
    Ok(out)
}

/// The sentence of an error in either format, or the beginning of whatever came.
fn message_of(body: &[u8]) -> String {
    let text = String::from_utf8_lossy(body);
    let value: Value = serde_json::from_str(&text).unwrap_or_default();
    value["error"]["message"].as_str().map_or_else(|| text.chars().take(200).collect(), str::to_owned)
}

/// What a streamed answer was like.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Streamed {
    pub status: u16,
    pub events: u64,
    /// Milliseconds between the first and the last event.
    pub spread_ms: u64,
    /// The longest silence in it.
    pub gap_ms: u64,
    /// The closing event arrived.
    pub ended: bool,
    pub message: String,
}

async fn watch(body: Incoming) -> Streamed {
    let mut body = Limited::new(body, 4 * 1024 * 1024);
    let mut seen = Streamed::default();
    let (begin, mut last, mut rest) = (Instant::now(), None::<Instant>, Vec::new());
    let mut first = begin;
    let ms = |time: Duration| u64::try_from(time.as_millis()).unwrap_or(u64::MAX);
    loop {
        let frame = match timeout(Duration::from_secs(90), body.frame()).await {
            Ok(Some(Ok(frame))) => frame,
            Ok(None) => break,
            Ok(Some(Err(error))) => {
                seen.message = error.to_string();
                break;
            }
            Err(_) => {
                seen.message = "nothing came for 90 seconds".to_owned();
                break;
            }
        };
        let Ok(data) = frame.into_data() else { continue };
        rest.extend_from_slice(&data);
        while let Some(end) = rest.windows(2).position(|pair| pair == b"\n\n") {
            let event: Vec<u8> = rest.drain(..end + 2).collect();
            let now = Instant::now();
            match last {
                Some(before) => seen.gap_ms = seen.gap_ms.max(ms(now - before)),
                None => first = now,
            }
            last = Some(now);
            seen.events += 1;
            seen.spread_ms = ms(now - first);
            let event = String::from_utf8_lossy(&event);
            seen.ended |= event.contains("event: message_stop");
            if event.contains("event: error") {
                seen.message = message_of(event.split("data: ").nth(1).unwrap_or_default().as_bytes());
            }
        }
    }
    seen
}
