//! The server's side of a door: HTTP/1.1 from our own proxy on the same host. `axum` only routes; the loop that accepts
//! connections is ours, because three things have to be set that nobody else sets: how much the kernel holds for a
//! customer who stopped reading, when such a customer counts as gone, and how the server stops without cutting anybody
//! off.

use std::io;
use std::net::SocketAddr;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::task::{Context, Poll};
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::ConnectInfo;
use blance_common::Stop;
use http::Request;
use hyper::body::Incoming;
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper_util::rt::{TokioIo, TokioTimer};
use socket2::SockRef;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;
use tokio::time::{Instant, sleep};
use tower::ServiceExt as _;

use crate::time::{Alarm, Timer};

/// How long the loop rests when it can take nobody.
const PAUSE: Duration = Duration::from_millis(20);

/// Limits of a door.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// A customer who takes no byte for this long is treated as gone.
    pub stalled: Duration,
    /// How long a connection may wait for its next request. Longer than the proxy keeps it, or the proxy would use a
    /// connection that is just closing.
    pub idle: Duration,
    /// Open connections, idle ones included. Whoever comes when there are so many waits in the kernel until one ends. The
    /// proxy opens far fewer, so this only counts when something is wrong.
    pub connections: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self { stalled: Duration::from_secs(60), idle: Duration::from_secs(120), connections: 16_384 }
    }
}

/// A door that answers. Dropping it cuts every connection; [`Listening::finish`] lets them end.
pub struct Listening {
    addr: SocketAddr,
    /// `true`: take no new connections, and close those that are idle.
    closing: watch::Sender<bool>,
    connections: Arc<AtomicUsize>,
    stop: Stop,
}

impl Listening {
    /// Answers every request on this listener with the router. The address of the peer is in the request's extensions as
    /// `ConnectInfo<SocketAddr>`.
    pub fn start(listener: TcpListener, router: Router, limits: Limits) -> io::Result<Self> {
        let addr = listener.local_addr()?;
        let (closing, stop, connections) = (watch::Sender::new(false), Stop::new(), Arc::default());
        let desk = Desk { router, limits, closing: closing.clone(), stop: stop.clone(), connections };
        let connections = desk.connections.clone();
        stop.spawn(desk.accept(listener));
        Ok(Self { addr, closing, connections, stop })
    }

    /// Where it listens.
    pub const fn addr(&self) -> SocketAddr {
        self.addr
    }

    /// Open connections, idle ones included.
    pub fn connections(&self) -> usize {
        self.connections.load(Ordering::Relaxed)
    }

    /// Takes no new connections and waits until every running answer has ended. `false`: some were left after `most`, and
    /// have been cut.
    pub async fn finish(self, most: Duration) -> bool {
        self.closing.send_replace(true);
        let end = Instant::now() + most;
        while self.connections() > 0 && Instant::now() < end {
            sleep(Duration::from_millis(5)).await;
        }
        let is_clean = self.connections() == 0;
        self.stop.now();
        self.stop.wait(Duration::from_secs(5)).await;
        is_clean
    }
}

impl Drop for Listening {
    fn drop(&mut self) {
        self.stop.now();
    }
}

/// What every connection needs.
#[derive(Clone)]
struct Desk {
    router: Router,
    limits: Limits,
    closing: watch::Sender<bool>,
    stop: Stop,
    connections: Arc<AtomicUsize>,
}

/// Counts a connection as long as it lives.
struct Here(Arc<AtomicUsize>);

impl Drop for Here {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

impl Desk {
    async fn accept(self, listener: TcpListener) {
        let mut closing = self.closing.subscribe();
        loop {
            let is_full = self.connections.load(Ordering::Relaxed) >= self.limits.connections;
            let accepted = tokio::select! {
                _ = closing.wait_for(|closing| *closing) => return,
                accepted = listener.accept(), if !is_full => accepted,
                () = sleep(PAUSE), if is_full => continue,
            };
            let Ok((tcp, peer)) = accepted else {
                // No file descriptors left, for example. Asking again at once would only burn the processor.
                sleep(PAUSE).await;
                continue;
            };
            self.connections.fetch_add(1, Ordering::Relaxed);
            let (desk, here) = (self.clone(), Here(self.connections.clone()));
            self.stop.spawn(async move {
                let _here = here;
                desk.serve(tcp, peer).await;
            });
        }
    }

    async fn serve(self, tcp: TcpStream, peer: SocketAddr) {
        let _ = tcp.set_nodelay(true);
        // The peer is on the same host, so a small buffer costs no speed. By default Linux would hold megabytes for every
        // customer who has stopped reading, and we would notice much later.
        let _ = SockRef::from(&tcp).set_send_buffer_size(128 * 1024);
        let io = TokioIo::new(StallGuard::new(tcp, self.limits.stalled, Timer::default()));
        let router = self.router;
        let service = service_fn(move |mut request: Request<Incoming>| {
            request.extensions_mut().insert(ConnectInfo(peer));
            router.clone().oneshot(request.map(Body::new))
        });
        let connection = http1::Builder::new()
            .timer(TokioTimer::new())
            .header_read_timeout(self.limits.idle)
            .max_buf_size(64 * 1024)
            .half_close(false)
            .serve_connection(io, service);
        let mut connection = std::pin::pin!(connection);
        let mut closing = self.closing.subscribe();
        let is_done = tokio::select! {
            // Errors are customers who went away; the answer they had is settled by whoever made it.
            _ = connection.as_mut() => true,
            _ = closing.wait_for(|closing| *closing) => false,
        };
        if !is_done {
            connection.as_mut().graceful_shutdown();
            let _ = connection.await;
        }
    }
}

/// Ends a connection whose peer has stopped reading.
///
/// The limit has to sit on the socket: when a customer stops reading, hyper stops asking the answer for more, so a timer
/// inside the answer would never run.
struct StallGuard<T> {
    io: T,
    limit: Duration,
    timer: Timer,
    alarm: Option<Alarm>,
    is_waiting: bool,
}

impl<T> StallGuard<T> {
    fn new(io: T, limit: Duration, timer: Timer) -> Self {
        Self { io, limit, timer, alarm: None, is_waiting: false }
    }

    fn watch<R>(&mut self, cx: &mut Context<'_>, result: Poll<io::Result<R>>) -> Poll<io::Result<R>> {
        if result.is_ready() {
            self.is_waiting = false;
            return result;
        }
        let end = self.timer.now() + self.limit;
        let alarm = self.alarm.get_or_insert_with(|| self.timer.alarm(end));
        if !self.is_waiting {
            alarm.set(end);
            self.is_waiting = true;
        }
        match Pin::new(alarm).poll(cx) {
            Poll::Ready(()) => {
                Poll::Ready(Err(io::Error::new(io::ErrorKind::TimedOut, "the client has stopped reading")))
            }
            Poll::Pending => Poll::Pending,
        }
    }
}

impl<T: AsyncRead + Unpin> AsyncRead for StallGuard<T> {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.io).poll_read(cx, buf)
    }
}

impl<T: AsyncWrite + Unpin> AsyncWrite for StallGuard<T> {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        let result = Pin::new(&mut self.io).poll_write(cx, buf);
        self.watch(cx, result)
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        parts: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        let result = Pin::new(&mut self.io).poll_write_vectored(cx, parts);
        self.watch(cx, result)
    }

    fn is_write_vectored(&self) -> bool {
        self.io.is_write_vectored()
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.io).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.io).poll_shutdown(cx)
    }
}
