//! Warm HTTP/2 connections: opened before anybody needs them and opened again as soon as they close, so that no
//! customer waits for a handshake across an ocean.
//!
//! Two connections are always kept. When both are busy, further ones are opened before anybody has to wait for them, and
//! closed again when nobody uses them. A provider that does not speak HTTP/2 is noticed at the first handshake; from then on
//! its requests go through the [`Pool`](super::pool::Pool).

use std::future::poll_fn;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, PoisonError, RwLock};
use std::task::Poll;
use std::time::Duration;

use arc_swap::ArcSwapOption;
use blance_common::Stop;
use http::{Request, Response};
use hyper::body::Incoming;
use hyper::client::conn::http2::{self, SendRequest};
use hyper_util::rt::{TokioIo, TokioTimer};
use tokio::sync::{Mutex, Notify, watch};
use tokio::time::{Instant, sleep, timeout};

use super::address::Target;
use super::dial::{DialError, Dialer, Socket};
use super::pieces::Pieces;
use super::{SendError, Tasks};

/// Connections that are always open.
const KEEP: usize = 2;
/// The most streams on one connection. Providers allow 100 or more.
const FULL: usize = 80;
/// Until the provider has said how many it allows, which takes one round trip.
const UNTIL_IT_IS_KNOWN: usize = 1;
/// Rounds of five seconds without a stream before a further connection is closed.
const UNUSED: usize = 12;
const MOST_CONNECTIONS: usize = 64;
/// One customer who stops reading can hold back at most the window of the own stream. The window of the connection is
/// larger than those of all its streams together, so nobody else has to wait (35-security.md 3).
const STREAM_WINDOW: u32 = 256 * 1024;
const CONNECTION_WINDOW: u32 = 32 * 1024 * 1024;
const PAUSE: Duration = Duration::from_millis(100);
const LONGEST_PAUSE: Duration = Duration::from_secs(30);
/// How long a provider without HTTP/2 is believed.
const ASK_AGAIN: Duration = Duration::from_secs(600);

type Sender = SendRequest<Pieces>;

/// A place for one connection.
#[derive(Debug, Default)]
pub(crate) struct Slot {
    line: ArcSwapOption<Sender>,
    streams: AtomicUsize,
    /// How many streams the provider allows on this connection.
    allowed: AtomicUsize,
    /// How many times in a row it was found without a stream.
    unused: AtomicUsize,
}

/// Drives a connection.
type Driver = http2::Connection<TokioIo<Socket>, Pieces, Tasks>;

impl Slot {
    /// The connection, unless it is closed or closing.
    fn open(&self) -> Option<Arc<Sender>> {
        self.line.load_full().filter(|line| !line.is_closed())
    }

    fn streams(&self) -> usize {
        self.streams.load(Ordering::Relaxed)
    }

    /// How many streams it should have at most.
    fn room(&self) -> usize {
        self.allowed.load(Ordering::Relaxed).clamp(1, FULL)
    }

    fn is_full(&self) -> bool {
        self.streams() >= self.room()
    }

    /// Whether the provider has said how many streams it allows.
    fn is_known(&self) -> bool {
        self.allowed.load(Ordering::Relaxed) != UNTIL_IT_IS_KNOWN
    }

    /// Three quarters full: time to open the next one.
    fn is_busy(&self) -> bool {
        self.is_known() && self.streams() >= (self.room() * 3).div_ceil(4)
    }

    /// Holds a connection until it takes no more requests. It ends when the provider says goodbye, on a missed ping and on
    /// every socket error. After a goodbye hyper lets running streams finish.
    async fn hold(&self, sender: Sender, driver: Driver, news: &watch::Sender<News>) {
        self.allowed.store(driver.current_max_send_streams(), Ordering::Relaxed);
        self.line.store(Some(Arc::new(sender)));
        let mut driver = std::pin::pin!(driver);
        // Whatever arrives wakes this: the limit of the provider counts from the moment it is known.
        poll_fn(|cx| {
            let is_over = driver.as_mut().poll(cx).is_ready();
            let allowed = driver.current_max_send_streams();
            if self.allowed.swap(allowed, Ordering::Relaxed) != allowed {
                // Whoever waited for this looks again.
                news.send_modify(|_| {});
            }
            if is_over || self.open().is_none() { Poll::Ready(()) } else { Poll::Pending }
        })
        .await;
        self.line.store(None);
    }
}

/// One stream of a connection, counted as long as its answer lasts.
#[derive(Debug)]
pub(crate) struct Lease(Arc<Slot>);

impl Lease {
    fn new(slot: Arc<Slot>) -> Self {
        slot.streams.fetch_add(1, Ordering::Relaxed);
        Self(slot)
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        self.0.streams.fetch_sub(1, Ordering::Relaxed);
    }
}

/// What the keepers have found out.
#[derive(Clone, Debug, Default)]
struct News {
    /// Counts connections that were opened.
    opened: u64,
    /// Counts attempts that failed.
    failed: u64,
    last: Option<DialError>,
    is_http1: bool,
}

/// The connections to one provider.
pub(crate) struct Warm {
    dialer: Dialer,
    target: Arc<Target>,
    /// The first [`KEEP`] are looked after by a keeper each; the others were opened because it was busy.
    slots: RwLock<Vec<Arc<Slot>>>,
    growing: Mutex<()>,
    /// A further connection is on its way although nobody waits for it yet.
    is_growing: AtomicBool,
    news: watch::Sender<News>,
    /// Somebody waits for a connection: try now, not after the pause.
    wanted: Notify,
    dials: Arc<AtomicU64>,
    stop: Stop,
}

/// What a request goes out on.
pub(crate) enum Line {
    Http2(Lease, Sender),
    /// This provider has no HTTP/2.
    Http1,
}

impl Warm {
    pub fn new(dialer: Dialer, target: Arc<Target>, dials: Arc<AtomicU64>, stop: Stop) -> Arc<Self> {
        let slots = (0..KEEP).map(|_| Arc::default()).collect();
        let (growing, news, wanted) = (Mutex::default(), watch::Sender::default(), Notify::new());
        let is_growing = AtomicBool::new(false);
        Arc::new(Self { dialer, target, slots: RwLock::new(slots), growing, is_growing, news, wanted, dials, stop })
    }

    /// Opens the connections and keeps them open until the provider is given up.
    pub fn start(self: &Arc<Self>) {
        let slots: Vec<Arc<Slot>> = self.slots.read().unwrap_or_else(PoisonError::into_inner).clone();
        for slot in slots {
            let warm = self.clone();
            self.stop.spawn(async move { warm.keep(&slot).await });
        }
        let warm = self.clone();
        self.stop.spawn(async move {
            loop {
                sleep(Duration::from_secs(5)).await;
                warm.close_unused();
            }
        });
    }

    async fn keep(&self, slot: &Slot) {
        let mut pause = PAUSE;
        loop {
            match self.open().await {
                Ok(Some((sender, driver))) => {
                    pause = PAUSE;
                    // The place is filled before the news goes out, so whoever hears it finds the connection.
                    let mut held = std::pin::pin!(slot.hold(sender, driver, &self.news));
                    let is_over = futures_util::poll!(held.as_mut()).is_ready();
                    self.news.send_modify(|news| (news.opened, news.is_http1) = (news.opened + 1, false));
                    if !is_over {
                        held.await;
                    }
                }
                Ok(None) => {
                    self.news.send_modify(|news| news.is_http1 = true);
                    sleep(ASK_AGAIN).await;
                }
                Err(error) => {
                    self.news.send_modify(|news| (news.failed, news.last) = (news.failed + 1, Some(error)));
                    tokio::select! {
                        () = sleep(pause) => {}
                        () = self.wanted.notified() => {}
                    }
                    pause = (pause * 2).min(LONGEST_PAUSE);
                }
            }
        }
    }

    /// Opens one connection. `None`: the provider does not speak HTTP/2.
    async fn open(&self) -> Result<Option<(Sender, Driver)>, DialError> {
        self.dials.fetch_add(1, Ordering::Relaxed);
        let (socket, is_http2) = self.dialer.dial(&self.target).await?;
        if !is_http2 {
            return Ok(None);
        }
        http2::Builder::new(Tasks(self.stop.clone()))
            .timer(TokioTimer::new())
            .initial_stream_window_size(STREAM_WINDOW)
            .initial_connection_window_size(CONNECTION_WINDOW)
            .initial_max_send_streams(UNTIL_IT_IS_KNOWN)
            .max_concurrent_reset_streams(1024)
            .keep_alive_interval(Duration::from_secs(30))
            .keep_alive_timeout(Duration::from_secs(10))
            .keep_alive_while_idle(true)
            .handshake(TokioIo::new(socket))
            .await
            .map(Some)
            .map_err(|error| DialError::Http(error.to_string()))
    }

    fn all(&self) -> Vec<Arc<Slot>> {
        self.slots.read().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// The open connection with the fewest streams, a full one only when all of them are.
    fn best(&self) -> Option<(Arc<Slot>, Arc<Sender>)> {
        let slots = self.slots.read().unwrap_or_else(PoisonError::into_inner);
        let open = slots.iter().filter_map(|slot| slot.open().map(|line| (slot, line)));
        open.min_by_key(|(slot, _)| (slot.is_full(), slot.streams())).map(|(slot, line)| (slot.clone(), line))
    }

    /// A connection for one request. When there is none, the keepers try at once, and the result of that counts.
    pub async fn line(self: &Arc<Self>) -> Result<Line, DialError> {
        let mut news = self.news.subscribe();
        loop {
            if news.borrow_and_update().is_http1 {
                return Ok(Line::Http1);
            }
            let before = news.borrow().failed;
            if let Some((slot, line)) = self.best() {
                if !slot.is_full() {
                    if slot.is_busy() && !self.is_growing.swap(true, Ordering::Relaxed) {
                        let warm = self.clone();
                        self.stop.spawn(async move {
                            let _ = warm.grow(Slot::is_busy).await;
                            warm.is_growing.store(false, Ordering::Relaxed);
                        });
                    }
                    return Ok(Line::Http2(Lease::new(slot), Sender::clone(&line)));
                }
                // The limit arrives within one round trip. That is sooner than another connection.
                if !slot.is_known() && timeout(Duration::from_secs(1), news.changed()).await.is_ok() {
                    continue;
                }
                if self.grow(Slot::is_full).await.is_err() {
                    // Better to wait for a stream there than to fail.
                    return Ok(Line::Http2(Lease::new(slot), Sender::clone(&line)));
                }
                continue;
            }
            self.wanted.notify_one();
            let found = news.wait_for(|news| news.is_http1 || news.failed > before || self.best().is_some()).await;
            match found {
                Ok(news) if news.failed > before && self.best().is_none() => {
                    return Err(news.last.clone().unwrap_or(DialError::TooSlow));
                }
                Ok(_) => {}
                Err(_) => return Err(DialError::TooSlow),
            }
        }
    }

    /// Opens a further connection, one at a time: whoever waited for the last one looks again first whether it is still
    /// needed.
    async fn grow(self: &Arc<Self>, is_needed: fn(&Slot) -> bool) -> Result<(), DialError> {
        let _alone = self.growing.lock().await;
        if self.best().is_some_and(|(slot, _)| !is_needed(&slot)) {
            return Ok(());
        }
        if self.all().len() >= MOST_CONNECTIONS {
            return Err(DialError::Http("this provider has the largest number of connections".to_owned()));
        }
        let Some((sender, driver)) = self.open().await? else { return Err(DialError::TooSlow) };
        let (slot, place) = (Arc::<Slot>::default(), self.slots.write());
        slot.allowed.store(driver.current_max_send_streams(), Ordering::Relaxed);
        slot.line.store(Some(Arc::new(sender.clone())));
        place.unwrap_or_else(PoisonError::into_inner).push(slot.clone());
        let warm = self.clone();
        self.stop.spawn(async move { slot.hold(sender, driver, &warm.news).await });
        Ok(())
    }

    /// Dropping the last handle closes a connection.
    fn close_unused(&self) {
        let mut number = 0;
        self.slots.write().unwrap_or_else(PoisonError::into_inner).retain(|slot| {
            number += 1;
            let unused = if slot.streams() > 0 { 0 } else { slot.unused.load(Ordering::Relaxed) + 1 };
            slot.unused.store(unused, Ordering::Relaxed);
            number <= KEEP || (unused < UNUSED && slot.open().is_some())
        });
    }

    /// How many connections are open.
    pub fn connections(&self) -> usize {
        self.all().iter().filter(|slot| slot.open().is_some()).count()
    }

    /// Whether the provider was found to have no HTTP/2.
    pub fn is_http1(&self) -> bool {
        self.news.borrow().is_http1
    }
}

/// Sends a request on a connection that was chosen for it. The request comes back when it certainly never left.
pub(crate) async fn send(
    mut sender: Sender,
    request: Request<Pieces>,
) -> Result<Response<Incoming>, (SendError, Option<Request<Pieces>>)> {
    match sender.try_send_request(request).await {
        Ok(response) => Ok(response),
        Err(mut error) => {
            let back = error.take_message();
            Err((SendError::Broken(error.into_error().to_string()), back))
        }
    }
}

/// The time a request waited for a connection, in microseconds. 0: it was there.
pub(crate) fn waited(began: Instant) -> u64 {
    // Choosing one takes less than this.
    let time = u64::try_from(began.elapsed().as_micros()).unwrap_or(u64::MAX);
    if time < 200 { 0 } else { time }
}
