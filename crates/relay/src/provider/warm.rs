//! Warm HTTP/2 connections: opened before anybody needs them and opened again as soon as they close, so that no
//! customer waits for a handshake across an ocean.
//!
//! Two connections are always kept. When both are busy, further ones are opened before anybody has to wait for them, and
//! closed again when nobody uses them. None of them gets old: the next one is there before it retires. A provider that
//! does not speak HTTP/2 is noticed at the first handshake; from then on its requests go through the
//! [`Pool`](super::pool::Pool).

use std::future::poll_fn;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use futures_util::future::{Either, select};
use tokio::sync::{Notify, watch};
use tokio::time::{Instant, sleep};

use super::dial::{DialError, Road};
use super::http2::{Driver, FULL, Sender, agree, room};

/// Connections that are always open.
const KEEP: usize = 2;
const MOST_CONNECTIONS: usize = 64;
/// A further connection that nobody uses is closed after this time.
const UNUSED: Duration = Duration::from_secs(60);
/// After this time a connection takes no new requests; those that run on it end in peace. The memory that the HTTP library
/// has once needed for waiting pieces stays with the connection, and the provider's name may lead somewhere else by now.
const MOST_AGE: Duration = Duration::from_secs(600);
const PAUSE: Duration = Duration::from_millis(100);
const LONGEST_PAUSE: Duration = Duration::from_secs(30);
/// How long a provider without HTTP/2 is believed.
const ASK_AGAIN: Duration = Duration::from_secs(600);
/// After a further connection could not be opened, the next one is tried no sooner than this.
const REFUSED: Duration = Duration::from_secs(5);

/// An open connection.
struct Connection {
    id: u64,
    sender: Sender,
    /// Requests on it whose answer has not ended.
    requests: usize,
    /// How many it should have at most.
    room: usize,
    opened: Instant,
    /// Since when it has no request.
    unused_since: Instant,
    /// One of the [`KEEP`], which a keeper looks after.
    is_kept: bool,
}

impl Connection {
    fn is_full(&self) -> bool {
        self.requests >= self.room
    }
}

#[derive(Default)]
struct State {
    open: Vec<Connection>,
    /// The number of the last connection.
    last_id: u64,
    /// Requests that wait for a place.
    waiting: usize,
    /// Further connections that are on their way.
    coming: usize,
    /// Until then no further one is tried.
    refused_until: Option<Instant>,
}

impl State {
    fn usable(&mut self) -> impl Iterator<Item = &mut Connection> {
        self.open.iter_mut().filter(|connection| !connection.sender.is_closed())
    }

    fn find(&mut self, id: u64) -> Option<&mut Connection> {
        self.open.iter_mut().find(|connection| connection.id == id)
    }
}

/// What the keepers have found out. Whoever waits looks again at every change.
#[derive(Clone, Debug, Default)]
struct News {
    /// Counts attempts of the keepers that failed.
    failed: u64,
    last: Option<DialError>,
    is_http1: bool,
}

/// The connections to one provider.
pub(crate) struct Warm {
    road: Road,
    state: Mutex<State>,
    news: watch::Sender<News>,
    /// Somebody waits for a connection: try now, not after the pause.
    wanted: Notify,
}

/// A place on a connection, held as long as the answer lasts.
pub(crate) struct Lease {
    warm: Arc<Warm>,
    id: u64,
}

impl Drop for Lease {
    fn drop(&mut self) {
        self.warm.give_back(self.id);
    }
}

/// What a request goes out on.
pub(crate) enum Line {
    Http2(Lease, Sender),
    /// This provider has no HTTP/2.
    Http1,
}

/// A request that waits for a place. It is counted, so that enough connections are opened.
struct Waiting<'a> {
    warm: &'a Warm,
    is_over: bool,
}

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        if !self.is_over {
            self.warm.state().waiting -= 1;
        }
    }
}

impl Warm {
    pub fn new(road: Road) -> Arc<Self> {
        Arc::new(Self { road, state: Mutex::default(), news: watch::Sender::default(), wanted: Notify::new() })
    }

    /// Opens the connections and keeps them open until the provider is given up.
    pub fn start(self: &Arc<Self>) {
        for _ in 0..KEEP {
            let warm = self.clone();
            self.road.stop.spawn(async move { warm.keep().await });
        }
        let warm = self.clone();
        self.road.stop.spawn(async move {
            loop {
                sleep(Duration::from_secs(5)).await;
                warm.close_unused();
            }
        });
    }

    /// Lets go of further connections that are not needed or too old. Without a handle a connection ends with its last
    /// request.
    fn close_unused(&self) {
        let now = self.road.timer.now();
        let since = |moment: Instant| now.saturating_duration_since(moment);
        let is_needed = |c: &Connection| c.requests > 0 || since(c.unused_since) < UNUSED;
        self.state().open.retain(|c| c.is_kept || (is_needed(c) && since(c.opened) < MOST_AGE));
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    async fn keep(self: Arc<Self>) {
        let (mut pause, mut last) = (PAUSE, None);
        loop {
            let began = Instant::now();
            match self.open().await {
                Ok(Some((sender, driver))) => {
                    let id = self.enter(sender, &driver, true);
                    // The one before is too old. From now on nobody else begins there.
                    if let Some(last) = last.take() {
                        self.leave(last);
                    }
                    let work = Box::pin(self.clone().drive(id, driver));
                    let age = std::pin::pin!(self.road.timer.sleep(MOST_AGE));
                    if let Either::Right((_, work)) = select(work, age).await {
                        self.road.stop.spawn(work);
                        (pause, last) = (PAUSE, Some(id));
                        continue;
                    }
                    // A provider that says goodbye at once is not asked again at once.
                    if began.elapsed() > LONGEST_PAUSE {
                        pause = PAUSE;
                        continue;
                    }
                }
                Ok(None) => {
                    self.news.send_modify(|news| news.is_http1 = true);
                    sleep(ASK_AGAIN).await;
                    continue;
                }
                Err(error) => self.news.send_modify(|news| (news.failed, news.last) = (news.failed + 1, Some(error))),
            }
            tokio::select! {
                () = sleep(pause) => {}
                () = self.wanted.notified() => {}
            }
            pause = (pause * 2).min(LONGEST_PAUSE);
        }
    }

    /// Opens a connection and notes how that went. `None`: the provider does not speak HTTP/2.
    async fn open(&self) -> Result<Option<(Sender, Driver)>, DialError> {
        let result = self.dial().await;
        match &result {
            Ok(_) => self.road.health.connected(),
            // While another one is open, the provider is there.
            Err(error) if self.connections() > 0 => self.road.health.note(error),
            Err(error) => self.road.health.unreachable(error),
        }
        result
    }

    async fn dial(&self) -> Result<Option<(Sender, Driver)>, DialError> {
        let (socket, is_http2) = self.road.dial().await?;
        if !is_http2 {
            return Ok(None);
        }
        agree(socket, self.road.stop.clone()).await.map(Some)
    }

    /// Lets requests use a new connection.
    fn enter(&self, sender: Sender, driver: &Driver, is_kept: bool) -> u64 {
        let (now, room) = (self.road.timer.now(), room(driver));
        let mut state = self.state();
        state.last_id += 1;
        if !is_kept {
            state.coming -= 1;
        }
        let id = state.last_id;
        state.open.push(Connection { id, sender, requests: 0, room, opened: now, unused_since: now, is_kept });
        drop(state);
        self.news.send_modify(|news| news.is_http1 = false);
        id
    }

    /// No further request gets this connection.
    fn leave(&self, id: u64) -> Option<Connection> {
        let mut state = self.state();
        let place = state.open.iter().position(|connection| connection.id == id)?;
        Some(state.open.swap_remove(place))
    }

    /// Works for a connection until it ends: when the provider says goodbye, on a missed ping, on every socket error, or when
    /// nobody has a handle to it any more. In good cases running requests finish before.
    async fn drive(self: Arc<Self>, id: u64, mut driver: Driver) {
        let mut last = room(&driver);
        let end = poll_fn(|cx| {
            let end = Pin::new(&mut driver).poll(cx);
            // Every request comes by here, so a limit that the provider changes is noticed soon.
            let now = room(&driver);
            if now != last {
                last = now;
                if let Some(connection) = self.state().find(id) {
                    connection.room = now;
                }
            }
            end
        });
        let end = end.await;
        // One that breaks while nobody uses it has done no harm: some providers end quiet connections like that.
        if let (Err(why), Some(was)) = (end, self.leave(id).filter(|was| was.requests > 0)) {
            self.road.health.broke(was.opened, &why);
        }
    }

    /// Takes a place on the open connection with the fewest requests. `anywhere`: also on a full one, where the request
    /// waits for its turn.
    fn take(self: &Arc<Self>, waiting: &mut Option<Waiting<'_>>, anywhere: bool) -> Option<Line> {
        let mut state = self.state();
        let best = state.usable().filter(|c| anywhere || !c.is_full()).min_by_key(|c| c.requests)?;
        best.requests += 1;
        let line = Line::Http2(Lease { warm: self.clone(), id: best.id }, best.sender.clone());
        let is_busy = best.requests * 4 >= best.room * 3;
        // In one step with the place: whoever counts in between must not find a request that waits and one that runs.
        if let Some(waiting) = waiting.as_mut().filter(|waiting| !waiting.is_over) {
            waiting.is_over = true;
            state.waiting -= 1;
        }
        // Even the best one is three quarters full: time to open the next, before anybody has to wait for it.
        if is_busy && state.coming == 0 {
            self.open_another(&mut state);
        }
        Some(line)
    }

    /// Counts a request that waits.
    fn wait_for_place(&self) -> Waiting<'_> {
        self.state().waiting += 1;
        Waiting { warm: self, is_over: false }
    }

    /// Opens as many further connections as all requests that wait need together. `false`: none is on its way, and none can
    /// be opened now.
    fn open_enough(self: &Arc<Self>) -> bool {
        let mut state = self.state();
        let free: usize = state.usable().map(|c| c.room.saturating_sub(c.requests)).sum();
        let room = state.usable().map(|c| c.room).max().unwrap_or(FULL);
        while state.waiting > free + state.coming * room && self.open_another(&mut state) {}
        state.coming > 0 || free > 0
    }

    fn open_another(self: &Arc<Self>, state: &mut State) -> bool {
        let is_refused = state.refused_until.is_some_and(|until| self.road.timer.now() < until);
        if is_refused || state.open.len() + state.coming >= MOST_CONNECTIONS {
            return false;
        }
        state.coming += 1;
        let warm = self.clone();
        self.road.stop.spawn(async move {
            if let Ok(Some((sender, driver))) = warm.open().await {
                let id = warm.enter(sender, &driver, false);
                return warm.drive(id, driver).await;
            }
            let mut state = warm.state();
            state.coming -= 1;
            state.refused_until = Some(warm.road.timer.now() + REFUSED);
            drop(state);
            warm.news.send_modify(|_| {});
        });
        true
    }

    fn give_back(&self, id: u64) {
        let mut state = self.state();
        let is_awaited = state.waiting > 0;
        if let Some(connection) = state.find(id) {
            connection.requests -= 1;
            connection.unused_since = self.road.timer.now();
        }
        drop(state);
        if is_awaited {
            self.news.send_modify(|_| {});
        }
    }

    /// A connection for one request. When there is none, the keepers try at once, and the result of that counts.
    pub async fn line(self: &Arc<Self>) -> Result<Line, DialError> {
        let mut news = self.news.subscribe();
        let failed_before = news.borrow().failed;
        let mut waiting = None;
        loop {
            let now = news.borrow_and_update().clone();
            if now.is_http1 {
                return Ok(Line::Http1);
            }
            if let Some(line) = self.take(&mut waiting, false) {
                return Ok(line);
            }
            if self.connections() == 0 {
                if now.failed > failed_before {
                    return Err(now.last.unwrap_or(DialError::TooSlow));
                }
                self.wanted.notify_one();
            } else if waiting.is_none() {
                // First it is counted, and then it looks again: a place that came free in between was told to nobody.
                waiting = Some(self.wait_for_place());
                continue;
            } else if !self.open_enough()
                && let Some(line) = self.take(&mut waiting, true)
            {
                // Better to wait for a turn on a full connection than to fail.
                return Ok(line);
            }
            news.changed().await.map_err(|_| DialError::TooSlow)?;
        }
    }

    /// How many connections are open.
    pub fn connections(&self) -> usize {
        self.state().usable().count()
    }

    /// Whether the provider was found to have no HTTP/2.
    pub fn is_http1(&self) -> bool {
        self.news.borrow().is_http1
    }
}
