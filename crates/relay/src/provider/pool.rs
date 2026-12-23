//! HTTP/1.1 connections, for providers that do not offer HTTP/2. One connection carries one request at a time and is used
//! again afterwards.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::task::{Context, Poll};
use std::time::Duration;

use blance_common::Stop;
use futures_util::FutureExt as _;
use futures_util::future::BoxFuture;
use http::{Request, Response, Uri};
use hyper::body::Incoming;
use hyper_util::client::legacy::connect::{Connected, Connection};
use hyper_util::client::legacy::{Client, Error};
use hyper_util::rt::{TokioIo, TokioTimer};
use tower::Service;

use super::address::Target;
use super::dial::{DialError, Dialer, Socket};
use super::pieces::Pieces;
use super::{SendError, Tasks};

/// The pool of one provider.
pub(crate) struct Pool {
    client: Client<Connector, Pieces>,
}

impl Pool {
    pub fn new(dialer: Dialer, target: Arc<Target>, dials: Arc<AtomicU64>, stop: Stop) -> Self {
        let client = Client::builder(Tasks(stop))
            .pool_idle_timeout(Duration::from_secs(90))
            .pool_max_idle_per_host(128)
            .pool_timer(TokioTimer::new())
            .timer(TokioTimer::new())
            .http1_max_buf_size(64 * 1024)
            .build(Connector { dialer, target, dials });
        Self { client }
    }

    /// Sends a request. The library itself sends it again on another connection when it certainly never left.
    pub async fn send(&self, request: Request<Pieces>) -> Result<Response<Incoming>, SendError> {
        self.client.request(request).await.map_err(|error| explain(&error))
    }
}

fn explain(error: &Error) -> SendError {
    let mut cause: Option<&(dyn std::error::Error + 'static)> = Some(error);
    while let Some(inner) = cause {
        if let Some(dial) = inner.downcast_ref::<DialError>() {
            return SendError::NoConnection(dial.clone());
        }
        // The library's word for: not one byte of it was sent.
        if inner.downcast_ref::<hyper::Error>().is_some_and(hyper::Error::is_canceled) {
            return SendError::NoConnection(DialError::Http("it closed before the request left".to_owned()));
        }
        cause = inner.source();
    }
    if error.is_connect() {
        SendError::NoConnection(DialError::Http(error.to_string()))
    } else {
        SendError::Broken(error.to_string())
    }
}

/// Opens connections for the library, with our own check of the address.
#[derive(Clone)]
struct Connector {
    dialer: Dialer,
    target: Arc<Target>,
    dials: Arc<AtomicU64>,
}

impl Service<Uri> for Connector {
    type Response = TokioIo<Socket>;
    type Error = DialError;
    type Future = BoxFuture<'static, Result<TokioIo<Socket>, DialError>>;

    fn poll_ready(&mut self, _: &mut Context<'_>) -> Poll<Result<(), DialError>> {
        Poll::Ready(Ok(()))
    }

    /// The address in the request is ours too, so only the target counts.
    fn call(&mut self, _: Uri) -> Self::Future {
        let connector = self.clone();
        async move {
            connector.dials.fetch_add(1, Ordering::Relaxed);
            let (socket, _) = connector.dialer.dial(&connector.target).await?;
            Ok(TokioIo::new(socket))
        }
        .boxed()
    }
}

impl Connection for Socket {
    fn connected(&self) -> Connected {
        match self {
            // The provider may have learned HTTP/2 since we asked.
            Self::Tls(tls) if tls.get_ref().1.alpn_protocol() == Some(b"h2") => Connected::new().negotiated_h2(),
            _ => Connected::new(),
        }
    }
}
