use std::convert::Infallible;
use std::fmt;
use std::net::{Ipv4Addr, SocketAddr};
use std::pin::{Pin, pin};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::task::{Context, Poll};
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::ConnectInfo;
use blance_common::Stop;
use bytes::Bytes;
use futures_util::future::BoxFuture;
use http::{Method, Request, Response, StatusCode};
use http_body::{Body as _, Frame, SizeHint};
use http_body_util::{BodyExt as _, Limited};
use hyper::body::Incoming;
use hyper::service::service_fn;
use hyper_util::rt::{TokioIo, TokioTimer};
use hyper_util::server::conn::auto;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpListener;
use tokio::sync::watch;
use tower::ServiceExt as _;

use super::call::{Call, End, Log};
use super::{PATIENCE, TestCa, Tls};

/// The connection closes without an answer, or without the rest of it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Lost;

impl fmt::Display for Lost {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the stand-in broke the connection, as its script says")
    }
}

impl std::error::Error for Lost {}

pub(crate) type Reply = Result<Response<Body>, Lost>;

type Handle = Arc<dyn Fn(Call) -> BoxFuture<'static, Reply> + Send + Sync>;

#[derive(Clone, Copy, Debug)]
pub(crate) struct Options {
    pub(crate) tls: Tls,
    pub(crate) idle_close: Option<Duration>,
    pub(crate) most_streams: u32,
    pub(crate) most_body: usize,
    /// Takes secrets out of a path before it is remembered.
    pub(crate) hide: Option<fn(&str) -> String>,
}

impl Default for Options {
    fn default() -> Self {
        Self { tls: Tls::Off, idle_close: None, most_streams: 100, most_body: 32 << 20, hide: None }
    }
}

#[derive(Clone)]
enum App {
    /// Reads the whole request, remembers it, then answers.
    Remembering(Handle),
    /// Hands everything to a router and remembers nothing.
    Router(Router),
}

#[derive(Debug, Default)]
struct Shared {
    log: Log,
    opened: AtomicUsize,
    open: watch::Sender<usize>,
    refuse: AtomicBool,
    /// Counted up to ask connections to close when they are idle.
    farewell: watch::Sender<usize>,
    /// Counted up to break connections at once.
    cut: watch::Sender<usize>,
}

/// A running server on a free port of 127.0.0.1. It stops when it is dropped.
pub struct Server {
    addr: SocketAddr,
    tls: bool,
    shared: Arc<Shared>,
    stop: Stop,
}

/// Runs a router on a free port, for tests that need a real address. `ConnectInfo<SocketAddr>` works.
pub async fn serve(router: Router) -> Server {
    Server::run(Options::default(), App::Router(router)).await
}

impl Server {
    pub(crate) async fn start<F, R>(options: Options, handle: F) -> Self
    where
        F: Fn(Call) -> R + Send + Sync + 'static,
        R: Future<Output = Reply> + Send + 'static,
    {
        Self::run(options, App::Remembering(Arc::new(move |call| Box::pin(handle(call))))).await
    }

    async fn run(options: Options, app: App) -> Self {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.expect("a free port of 127.0.0.1");
        let addr = listener.local_addr().expect("a bound socket has an address");
        let shared = Arc::new(Shared::default());
        let stop = Stop::new();
        let acceptor = match options.tls {
            Tls::Off => None,
            Tls::Http2 => Some(TestCa::shared().acceptor(&["h2", "http/1.1"])),
            Tls::Http1 => Some(TestCa::shared().acceptor(&["http/1.1"])),
        };
        let desk = Desk { options, app, shared: Arc::clone(&shared), stop: stop.clone() };
        stop.spawn(async move {
            loop {
                let Ok((socket, peer)) = listener.accept().await else {
                    // Out of file descriptors, for example. Trying again at once would only burn the processor.
                    tokio::time::sleep(Duration::from_millis(5)).await;
                    continue;
                };
                let number = desk.shared.opened.fetch_add(1, Ordering::SeqCst);
                if desk.shared.refuse.load(Ordering::SeqCst) {
                    continue;
                }
                let _ = socket.set_nodelay(true);
                let (own, acceptor) = (desk.clone(), acceptor.clone());
                desk.stop.spawn(async move {
                    let _here = Here::new(&own.shared.open);
                    match acceptor {
                        None => own.talk(socket, number, peer).await,
                        Some(acceptor) => {
                            if let Ok(socket) = acceptor.accept(socket).await {
                                own.talk(socket, number, peer).await;
                            }
                        }
                    }
                });
            }
        });
        Self { addr, tls: options.tls != Tls::Off, shared, stop }
    }

    /// `http://127.0.0.1:<port>`, or `https://localhost:<port>` with TLS. No slash at the end.
    pub fn url(&self) -> String {
        if self.tls { format!("https://localhost:{}", self.port()) } else { format!("http://{}", self.addr) }
    }

    /// Where it listens.
    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// The port.
    pub fn port(&self) -> u16 {
        self.addr.port()
    }

    /// Everything received so far, oldest first.
    pub fn seen(&self) -> Vec<Call> {
        self.shared.log.all()
    }

    /// The newest call. Ends the test when there was none.
    pub fn last(&self) -> Call {
        self.seen().pop().expect("the stand-in was called")
    }

    /// Forgets what was received. The numbers of later calls go on.
    pub fn forget(&self) {
        self.shared.log.forget();
    }

    /// Waits until this many calls are remembered and returns the last of them.
    pub async fn wait_for(&self, count: usize) -> Call {
        self.shared.log.wait(&format!("call {count}"), |calls| calls.get(count.max(1) - 1).cloned()).await
    }

    /// Waits for the first call that fits.
    pub async fn wait_for_call(&self, fits: impl Fn(&Call) -> bool) -> Call {
        self.shared.log.wait("the expected call", |calls| calls.iter().find(|call| fits(call)).cloned()).await
    }

    /// How many connections were ever made.
    pub fn connections_opened(&self) -> usize {
        self.shared.opened.load(Ordering::SeqCst)
    }

    /// How many connections are open now.
    pub fn connections_open(&self) -> usize {
        *self.shared.open.borrow()
    }

    /// Waits until exactly this many connections are open.
    pub async fn wait_for_connections(&self, count: usize) {
        let mut open = self.shared.open.subscribe();
        let found = tokio::time::timeout(PATIENCE, open.wait_for(|n| *n == count)).await;
        assert!(found.is_ok(), "{} connections are open, not {count}", self.connections_open());
    }

    /// Closes every connection as soon as it has no request, the way a service does when it is replaced.
    pub fn close_idle(&self) {
        self.shared.farewell.send_modify(|n| *n += 1);
    }

    /// Breaks every connection at once, also in the middle of an answer.
    pub fn cut_connections(&self) {
        self.shared.cut.send_modify(|n| *n += 1);
    }

    /// While `true`, new connections are closed before anything is read.
    pub fn refuse_connections(&self, refuse: bool) {
        self.shared.refuse.store(refuse, Ordering::SeqCst);
    }

    /// Stops and waits until the port is closed. Dropping the value stops as well, but does not wait.
    pub async fn shut_down(&self) {
        self.stop.now();
        assert!(self.stop.wait(PATIENCE).await, "the stand-in did not stop");
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.now();
    }
}

impl fmt::Debug for Server {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Server({})", self.url())
    }
}

/// Counts something as long as it lives.
struct Here(watch::Sender<usize>);

impl Here {
    fn new(count: &watch::Sender<usize>) -> Self {
        count.send_modify(|n| *n += 1);
        Self(count.clone())
    }
}

impl Drop for Here {
    fn drop(&mut self) {
        self.0.send_modify(|n| *n -= 1);
    }
}

/// What every connection needs.
#[derive(Clone)]
struct Desk {
    options: Options,
    app: App,
    shared: Arc<Shared>,
    stop: Stop,
}

/// Runs the streams of an HTTP/2 connection as tasks that end with the server.
#[derive(Clone)]
struct Tasks(Stop);

impl<F: Future<Output = ()> + Send + 'static> hyper::rt::Executor<F> for Tasks {
    fn execute(&self, task: F) {
        self.0.spawn(task);
    }
}

impl Desk {
    async fn talk<S>(self, socket: S, number: usize, peer: SocketAddr)
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        let mut builder = auto::Builder::new(Tasks(self.stop.clone()));
        builder.http1().timer(TokioTimer::new());
        builder.http2().timer(TokioTimer::new()).max_concurrent_streams(self.options.most_streams);
        // Running requests of this connection. It never goes back: every change counts as activity.
        let busy = watch::Sender::new(0_usize);
        let service = service_fn(|request: Request<Incoming>| {
            let (desk, here) = (self.clone(), Here::new(&busy));
            async move { desk.answer(request, number, peer, here).await }
        });
        let mut connection = pin!(builder.serve_connection(TokioIo::new(socket), service));
        let mut farewell = self.shared.farewell.subscribe();
        let mut cut = self.shared.cut.subscribe();
        farewell.mark_unchanged();
        cut.mark_unchanged();
        let mut leaving = false;
        loop {
            tokio::select! {
                // Errors are clients that went away, which is part of many tests.
                _ = connection.as_mut() => return,
                _ = cut.changed() => return,
                _ = farewell.changed(), if !leaving => leaving = true,
                () = idle_for(&busy, self.options.idle_close), if !leaving => leaving = true,
            }
            if leaving {
                connection.as_mut().graceful_shutdown();
            }
        }
    }

    async fn answer(self, request: Request<Incoming>, number: usize, peer: SocketAddr, here: Here) -> Reply {
        let handle = match self.app {
            App::Remembering(handle) => handle,
            App::Router(router) => {
                let mut request = request.map(Body::new);
                request.extensions_mut().insert(ConnectInfo(peer));
                let answer: Result<Response<Body>, Infallible> = router.oneshot(request).await;
                return answer.map_err(|never| match never {}).map(|response| {
                    response.map(|body| Body::new(Watched { body, call: None, head: false, _here: here }))
                });
            }
        };
        let (head, body) = request.into_parts();
        let body = match Limited::new(body, self.options.most_body).collect().await {
            Ok(body) => body.to_bytes(),
            Err(error) if error.is::<http_body_util::LengthLimitError>() => {
                return Ok(status_only(StatusCode::PAYLOAD_TOO_LARGE));
            }
            Err(_) => return Err(Lost),
        };
        let call = Call::new(number, &head, body);
        let mut kept = call.clone();
        if let Some(hide) = self.options.hide {
            kept.path = hide(&kept.path);
        }
        let call = Call { number: self.shared.log.add(kept).number, ..call };
        let watch = Watch { call: call.clone() };
        let answer = handle(call.clone()).await;
        match answer {
            Ok(response) => {
                call.answered(response.status());
                let head = head.method == Method::HEAD;
                Ok(response.map(|body| Body::new(Watched { body, call: Some(watch), head, _here: here })))
            }
            Err(Lost) => {
                call.finish(End::Broken);
                Err(Lost)
            }
        }
    }
}

fn status_only(status: StatusCode) -> Response<Body> {
    let mut response = Response::default();
    *response.status_mut() = status;
    response
}

/// Returns when the connection had no request for this long. Never without a limit.
async fn idle_for(busy: &watch::Sender<usize>, limit: Option<Duration>) {
    let Some(limit) = limit else { return std::future::pending().await };
    let mut changes = busy.subscribe();
    loop {
        // The sender is borrowed, so waiting cannot fail.
        let _ = changes.wait_for(|running| *running == 0).await;
        if tokio::time::timeout(limit, changes.changed()).await.is_err() {
            return;
        }
    }
}

/// Dropped before the answer was complete: the client has left.
struct Watch {
    call: Call,
}

impl Drop for Watch {
    fn drop(&mut self) {
        self.call.finish(End::ClientLeft);
    }
}

/// An answer that reports how far it came.
struct Watched {
    body: Body,
    call: Option<Watch>,
    head: bool,
    _here: Here,
}

impl http_body::Body for Watched {
    type Data = Bytes;
    type Error = axum::Error;

    fn poll_frame(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Result<Frame<Bytes>, axum::Error>>> {
        let frame = std::task::ready!(Pin::new(&mut self.body).poll_frame(cx));
        if let Some(Watch { call }) = &self.call {
            match &frame {
                Some(Ok(frame)) => call.sent(frame.data_ref().map_or(0, Bytes::len)),
                Some(Err(_)) => call.finish(End::Broken),
                None => call.finish(End::Complete),
            }
        }
        Poll::Ready(frame)
    }

    fn is_end_stream(&self) -> bool {
        self.body.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.body.size_hint()
    }
}

impl Drop for Watched {
    fn drop(&mut self) {
        // A body of known length is not asked again after its last byte, and that of a HEAD answer never.
        if (self.head || self.body.is_end_stream())
            && let Some(Watch { call }) = &self.call
        {
            call.finish(End::Complete);
        }
    }
}
