//! A provider without any manners: it answers at once, or at a fixed pace, and writes the time into every event.

use std::convert::Infallible;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::LazyLock;
use std::task::{Context, Poll, ready};
use std::time::{Duration, Instant};

use bytes::Bytes;
use http::{Request, Response, header};
use http_body::Frame;
use http_body_util::BodyExt as _;
use hyper::body::Incoming;
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper_util::rt::TokioIo;
use tokio::net::TcpListener;
use tokio::time::Sleep;

static START: LazyLock<Instant> = LazyLock::new(Instant::now);

/// Nanoseconds since this process began to measure.
pub fn stamp() -> u64 {
    u64::try_from(START.elapsed().as_nanos()).unwrap_or(u64::MAX)
}

struct Events {
    next: u64,
    deltas: u64,
    pace: Option<(Duration, Pin<Box<Sleep>>)>,
}

impl http_body::Body for Events {
    type Data = Bytes;
    type Error = Infallible;

    fn poll_frame(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Result<Frame<Bytes>, Infallible>>> {
        let (at, deltas) = (self.next, self.deltas);
        if at > deltas + 1 {
            return Poll::Ready(None);
        }
        if at > 0
            && let Some((gap, sleep)) = &mut self.pace
        {
            ready!(sleep.as_mut().poll(cx));
            let next = sleep.deadline() + *gap;
            sleep.as_mut().reset(next);
        }
        self.next += 1;
        let text = if at == 0 {
            concat!(
                "event: message_start\ndata: {\"type\":\"message_start\",\"message\":{\"id\":\"msg_1\",\"type\":\"message\",",
                "\"role\":\"assistant\",\"model\":\"m\",\"content\":[],\"stop_reason\":null,\"stop_sequence\":null,\"usage\":",
                "{\"input_tokens\":250,\"cache_creation_input_tokens\":0,\"cache_read_input_tokens\":0,\"output_tokens\":1}}}\n\n",
                "event: content_block_start\ndata: {\"type\":\"content_block_start\",\"index\":0,",
                "\"content_block\":{\"type\":\"text\",\"text\":\"\"}}\n\n"
            )
            .to_owned()
        } else if at <= deltas {
            format!(
                "event: content_block_delta\ndata: {{\"type\":\"content_block_delta\",\"index\":0,\"delta\":{{\"type\":\"text_delta\",\
                 \"text\":\"@{}@ lorem ipsum dolor\"}}}}\n\n",
                stamp()
            )
        } else {
            format!(
                "event: content_block_stop\ndata: {{\"type\":\"content_block_stop\",\"index\":0}}\n\nevent: message_delta\ndata: \
                 {{\"type\":\"message_delta\",\"delta\":{{\"stop_reason\":\"end_turn\",\"stop_sequence\":null}},\"usage\":\
                 {{\"output_tokens\":{deltas}}}}}\n\nevent: message_stop\ndata: {{\"type\":\"message_stop\"}}\n\n"
            )
        };
        Poll::Ready(Some(Ok(Frame::data(text.into()))))
    }
}

async fn answer(request: Request<Incoming>) -> Result<Response<Events>, hyper::Error> {
    let body = request.into_body().collect().await?.to_bytes();
    let body: serde_json::Value = serde_json::from_slice(&body).unwrap_or_default();
    let deltas = body["max_tokens"].as_u64().unwrap_or(16);
    let gap = Duration::from_millis(10);
    let is_paced = body["model"] == "paced";
    if is_paced {
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
    let pace = is_paced.then(|| (gap, Box::pin(tokio::time::sleep(gap))));
    let mut answer = Response::new(Events { next: 0, deltas, pace });
    answer.headers_mut().insert(header::CONTENT_TYPE, "text/event-stream; charset=utf-8".parse().unwrap());
    Ok(answer)
}

/// Listens on a free port of this machine.
pub async fn start() -> SocketAddr {
    LazyLock::force(&START);
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            let _ = socket.set_nodelay(true);
            tokio::spawn(http1::Builder::new().serve_connection(TokioIo::new(socket), service_fn(answer)));
        }
    });
    address
}
