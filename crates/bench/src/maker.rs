//! The stand-in for the model of both gateways: Anthropic's format, a chosen pace, and the time in every event. It speaks plain
//! HTTP/1.1 at one door and HTTP/2 over TLS at the other.

use std::convert::Infallible;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::task::{Context, Poll, ready};
use std::time::{Duration, Instant};

use blance_testkit::TestCa;
use bytes::Bytes;
use http::{Request, Response, Version, header};
use http_body::Frame;
use http_body_util::BodyExt as _;
use hyper::body::Incoming;
use hyper::service::service_fn;
use hyper_util::rt::{TokioExecutor, TokioIo};
use hyper_util::server::conn::auto;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpListener;
use tokio::time::Sleep;
use tokio_util::task::TaskTracker;

static START: LazyLock<Instant> = LazyLock::new(Instant::now);

/// Microseconds since this process began to measure: one clock for customers and model.
pub fn stamp() -> u64 {
    u64::try_from(START.elapsed().as_micros()).unwrap_or(u64::MAX)
}

/// How every answer goes.
#[derive(Clone, Copy, Debug)]
pub struct Pace {
    /// Until the first word.
    pub first: Duration,
    /// Between two events. Zero: all at once.
    pub gap: Duration,
    /// Events with words.
    pub events: u32,
}

impl Pace {
    pub fn whole(&self) -> Duration {
        self.first + self.gap * self.events
    }
}

/// Input tokens of every request, as the model counts them.
pub const INPUT_TOKENS: u32 = 250;

struct Answer {
    /// The next event: 0 is the head with the first words.
    next: u32,
    pace: Pace,
    arrived: u64,
    wait: Option<Pin<Box<Sleep>>>,
}

impl http_body::Body for Answer {
    type Data = Bytes;
    type Error = Infallible;

    fn poll_frame(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Result<Frame<Bytes>, Infallible>>> {
        let (at, pace) = (self.next, self.pace);
        if at > pace.events {
            return Poll::Ready(None);
        }
        if at > 0
            && let Some(sleep) = &mut self.wait
        {
            ready!(sleep.as_mut().poll(cx));
            // From the last moment on the plan, so that a late one does not delay all others.
            let next = sleep.deadline() + pace.gap;
            sleep.as_mut().reset(next);
        }
        self.next += 1;
        let words = |mark: String| {
            format!(
                "event: content_block_delta\ndata: {{\"type\":\"content_block_delta\",\"index\":0,\"delta\":\
                 {{\"type\":\"text_delta\",\"text\":\"{mark} satu dua tiga\"}}}}\n\n"
            )
        };
        let text = if at == 0 {
            format!(
                "event: message_start\ndata: {{\"type\":\"message_start\",\"message\":{{\"id\":\"msg_1\",\"type\":\"message\",\
                 \"role\":\"assistant\",\"model\":\"m\",\"content\":[],\"stop_reason\":null,\"stop_sequence\":null,\
                 \"usage\":{{\"input_tokens\":{INPUT_TOKENS},\"cache_creation_input_tokens\":0,\
                 \"cache_read_input_tokens\":0,\"output_tokens\":1}}}}}}\n\n\
                 event: content_block_start\ndata: {{\"type\":\"content_block_start\",\"index\":0,\
                 \"content_block\":{{\"type\":\"text\",\"text\":\"\"}}}}\n\n{}",
                words(format!("@{}@{}@", self.arrived, stamp()))
            )
        } else if at < pace.events {
            words(format!("@{}@", stamp()))
        } else {
            format!(
                "event: content_block_stop\ndata: {{\"type\":\"content_block_stop\",\"index\":0}}\n\n\
                 event: message_delta\ndata: {{\"type\":\"message_delta\",\"delta\":{{\"stop_reason\":\"end_turn\",\
                 \"stop_sequence\":null}},\"usage\":{{\"output_tokens\":{}}}}}\n\n\
                 event: message_stop\ndata: {{\"type\":\"message_stop\"}}\n\n",
                pace.events
            )
        };
        Poll::Ready(Some(Ok(Frame::data(text.into()))))
    }
}

/// Streams that one HTTP/2 connection may have, as usual.
const MOST_STREAMS: u32 = 100;

/// A model on this machine. It has two doors: plain HTTP/1.1, and TLS with HTTP/2 as the real ones have it.
pub struct Maker {
    plain: SocketAddr,
    secure: SocketAddr,
    own: Own,
}

/// What every connection knows.
#[derive(Clone)]
struct Own {
    pace: Arc<Mutex<Pace>>,
    /// Requests that came over HTTP/2.
    http2: Arc<AtomicUsize>,
    all: Arc<AtomicUsize>,
    tasks: TaskTracker,
}

impl Own {
    async fn talk<S: AsyncRead + AsyncWrite + Unpin + Send + 'static>(self, socket: S) {
        let serve = service_fn(move |request| answer(request, self.clone()));
        let mut http = auto::Builder::new(TokioExecutor::new());
        http.http2().max_concurrent_streams(MOST_STREAMS);
        // Whoever closes the connection early is no fault of this one.
        let _ = http.serve_connection(TokioIo::new(socket), serve).await;
    }
}

impl Maker {
    /// Listens on two free ports of this machine.
    pub async fn start() -> Self {
        LazyLock::force(&START);
        let first = Pace { first: Duration::ZERO, gap: Duration::ZERO, events: 10 };
        let own = Own {
            pace: Arc::new(Mutex::new(first)),
            http2: Arc::default(),
            all: Arc::default(),
            tasks: TaskTracker::new(),
        };
        let (plain, secure) = (open().await, open().await);
        let addresses = [&plain, &secure].map(|door| door.local_addr().unwrap());
        let here = own.clone();
        own.tasks.spawn(async move {
            while let Ok((socket, _)) = plain.accept().await {
                let _ = socket.set_nodelay(true);
                here.tasks.spawn(here.clone().talk(socket));
            }
        });
        let here = own.clone();
        let acceptor = TestCa::shared().acceptor(&["h2", "http/1.1"]);
        own.tasks.spawn(async move {
            while let Ok((socket, _)) = secure.accept().await {
                let _ = socket.set_nodelay(true);
                let (here, handshake) = (here.clone(), acceptor.accept(socket));
                here.tasks.clone().spawn(async move {
                    if let Ok(socket) = handshake.await {
                        here.talk(socket).await;
                    }
                });
            }
        });
        Self { plain: addresses[0], secure: addresses[1], own }
    }

    /// Plain HTTP/1.1.
    pub fn url(&self) -> String {
        format!("http://{}", self.plain)
    }

    /// TLS with HTTP/2. Whoever calls it must trust [`TestCa::shared`].
    pub fn secure_url(&self) -> String {
        format!("https://{}", self.secure)
    }

    /// Answers go like this from now on.
    pub fn go_at(&self, pace: Pace) {
        *self.own.pace.lock().unwrap() = pace;
    }

    /// Requests since the last call: those over HTTP/2, and all.
    pub fn count_anew(&self) -> (usize, usize) {
        (self.own.http2.swap(0, Ordering::Relaxed), self.own.all.swap(0, Ordering::Relaxed))
    }
}

async fn open() -> TcpListener {
    TcpListener::bind(("127.0.0.1", 0)).await.unwrap()
}

async fn answer(request: Request<Incoming>, own: Own) -> Result<Response<Answer>, hyper::Error> {
    let arrived = stamp();
    own.all.fetch_add(1, Ordering::Relaxed);
    if request.version() == Version::HTTP_2 {
        own.http2.fetch_add(1, Ordering::Relaxed);
    }
    let pace = *own.pace.lock().unwrap();
    request.into_body().collect().await?;
    if !pace.first.is_zero() {
        tokio::time::sleep(pace.first).await;
    }
    let wait = (!pace.gap.is_zero()).then(|| Box::pin(tokio::time::sleep(pace.gap)));
    let mut response = Response::new(Answer { next: 0, pace, arrived, wait });
    let kind = header::HeaderValue::from_static("text/event-stream; charset=utf-8");
    response.headers_mut().insert(header::CONTENT_TYPE, kind);
    Ok(response)
}
