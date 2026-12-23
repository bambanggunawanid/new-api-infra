//! One open stream: it waits for whatever comes first and says it in time.

use std::collections::HashMap;
use std::convert::Infallible;
use std::future::pending;
use std::pin::Pin;
use std::time::Duration;

use blance_accounts::Visit;
use blance_common::{Id, Ms, Req};
use blance_shapes::RequestRow;
use blance_store::live::Listener;
use blance_store::signals::Stop;
use blance_store::{Conn, Store, StoreError, facts};
use blance_views::RefusedGroup;
use bytes::Bytes;
use tokio::time::{Instant, Interval, MissedTickBehavior, interval_at, sleep_until};

use super::View;
use super::board::{Board, event};
use super::seats::Seat;
use crate::base::{Answer, Console, Parts, Who as _};

/// The times of a stream.
#[derive(Clone, Copy, Debug)]
pub struct Pace {
    /// A sign of life, and another look at the session.
    pub beat: Duration,
    /// Then the browser connects again.
    pub longest: Duration,
    /// News that come closer together are told together: at most four times a second.
    pub between: Duration,
    /// Another look at the database while something runs.
    pub look: Duration,
    /// A page that is loaded again as a whole waits so long before the next time.
    pub reload: Duration,
}

impl Default for Pace {
    fn default() -> Self {
        Self {
            beat: Duration::from_secs(15),
            longest: Duration::from_secs(30 * 60),
            between: Duration::from_millis(250),
            look: Duration::from_secs(1),
            reload: Duration::from_secs(10),
        }
    }
}

/// Refused requests are counted in memory and written once a second. So long a new one is looked for.
const REFUSED: Duration = Duration::from_secs(4);
/// What a browser waits before it connects again.
const RETRY: &str = "retry: 1000\n";

type Ended = Pin<Box<dyn Future<Output = ()> + Send>>;

/// See the module.
pub(super) struct Stream {
    who: Console,
    board: Board,
    parts: Parts,
    events: Listener,
    /// Ready when the session or everything of this customer was told to stop.
    ended: Ended,
    pace: Pace,
    /// News go out from then on.
    tell_at: Instant,
    reload_at: Instant,
    look: Interval,
    beat: Interval,
    end: Instant,
    /// Refused requests since then are looked for until this moment.
    refused: Option<(Ms, Instant)>,
    is_over: bool,
    first: Option<String>,
    _seat: Seat,
}

/// What the database says about the requests of a customer.
struct Seen {
    running: Vec<RequestRow>,
    refused: Vec<RefusedGroup>,
}

impl Stream {
    /// `from`: when the page was made. If anything has changed since then it is told to load again.
    pub async fn open(who: Console, view: View, from: Option<Ms>, seat: Seat, pace: Pace) -> Result<Self, StoreError> {
        let store = &who.web().store;
        let customer = who.customer().clone();
        let ended = when_ended(store, &who.visit).await;
        let (known, events) = store.listen(customer.user).await?;
        let (status, is_old) = store
            .read(move |c| {
                let is_old = from.map(|from| blance_views::changed_since(c, &customer, from)).transpose()?;
                Ok::<_, StoreError>((blance_views::status(c, &customer)?, is_old.unwrap_or(false)))
            })
            .await?;
        let tiles: HashMap<_, _> = known.keys.iter().map(|key| (key.id, key.tile)).collect();
        let mut board = Board::new(view, known.balance, status, tiles);
        board.runs_already(known.running);
        if is_old {
            board.load("resync", String::new());
        }
        let parts = who.page("").parts().map_err(|_: Answer| StoreError::NotFound("the templates"))?;
        let now = Instant::now();
        let every = |time: Duration| {
            let mut interval = interval_at(now + time, time);
            interval.set_missed_tick_behavior(MissedTickBehavior::Delay);
            interval
        };
        Ok(Self {
            board,
            parts,
            events,
            ended,
            pace,
            tell_at: now,
            reload_at: now + pace.reload,
            look: every(pace.look),
            beat: every(pace.beat),
            end: now + pace.longest,
            refused: None,
            is_over: false,
            first: Some(format!("{RETRY}\n")),
            _seat: seat,
            who,
        })
    }

    /// The body of the answer.
    pub fn chunks(self) -> impl futures_util::Stream<Item = Result<Bytes, Infallible>> {
        futures_util::stream::unfold(self, |mut stream| async move {
            let chunk = stream.next().await?;
            Some((Ok(Bytes::from(chunk)), stream))
        })
    }

    async fn next(&mut self) -> Option<String> {
        if let Some(first) = self.first.take() {
            return Some(first);
        }
        loop {
            if self.is_over {
                return None;
            }
            let has_news = self.board.has_news();
            if has_news && Instant::now() >= self.tell_at {
                self.tell_at = Instant::now() + self.pace.between;
                let now = self.now();
                let news = self.board.events(&self.parts, now);
                if !news.is_empty() {
                    return Some(format!("id: {}\n{news}", now.get()));
                }
                continue;
            }
            let looks = self.board.is_busy() || self.refused.is_some();
            tokio::select! {
                event = self.events.next() => match event {
                    Some(event) => {
                        let now = self.now();
                        if let blance_shapes::Live::Refused { at, .. } = &*event {
                            let from = self.refused.map_or(*at, |(from, _)| from);
                            self.refused = Some((from, Instant::now() + REFUSED));
                        }
                        self.board.hear(&event, now);
                    }
                    // This server is stopping: the other one has the streams.
                    None => return Some(self.last_words()),
                },
                () = &mut self.ended => {
                    if !self.is_signed_in().await {
                        return Some(self.last_words());
                    }
                    self.ended = when_ended(&self.who.web().store, &self.who.visit).await;
                }
                () = async { if has_news { sleep_until(self.tell_at).await } else { pending().await } } => {}
                _ = self.look.tick(), if looks => self.look_again().await,
                () = sleep_until(self.reload_at), if self.board.is_stale => {
                    self.board.is_stale = false;
                    self.reload_at = Instant::now() + self.pace.reload;
                    self.board.reload();
                }
                _ = self.beat.tick() => {
                    if !self.is_signed_in().await {
                        return Some(self.last_words());
                    }
                    self.look_at_status().await;
                    // Scripts do not see the comment, proxies do not count the event: each has its reader.
                    let mut beat = format!(":\nid: {}\n", self.now().get());
                    event(&mut beat, "beat", "1");
                    return Some(beat);
                }
                () = sleep_until(self.end) => return Some(self.last_words()),
            }
        }
    }

    fn now(&self) -> Ms {
        self.who.web().store.now()
    }

    /// The page loads itself again. Where nobody is signed in any more that leads to the sign-in page.
    fn last_words(&mut self) -> String {
        self.is_over = true;
        let mut words = RETRY.to_owned();
        event(&mut words, "resync", "");
        words
    }

    /// When nobody can tell, the stream goes on until the next look.
    async fn is_signed_in(&mut self) -> bool {
        self.who.web().accounts.is_signed_in(&self.who.visit).await.unwrap_or(true)
    }

    async fn look_at_status(&mut self) {
        let customer = self.who.customer().clone();
        match self.who.web().store.read(move |c| blance_views::status(c, &customer)).await {
            Ok(status) => self.board.status_is(status),
            Err(error) => tracing::warn!(%error, "a live page could not look at its account"),
        }
    }

    /// Requests may run on another server, whose bus is not heard here.
    async fn look_again(&mut self) {
        let refused = self.refused.map(|(from, _)| from);
        if self.refused.is_some_and(|(_, until)| Instant::now() >= until) {
            self.refused = None;
        }
        let customer = self.who.customer().clone();
        let user = customer.user;
        let read = move |c: &Conn| {
            let running = facts::running(c, user)?;
            let refused = refused.map(|from| blance_views::refused_since(c, &customer, from)).transpose()?;
            Ok::<_, StoreError>(Seen { running, refused: refused.unwrap_or_default() })
        };
        let store = self.who.web().store.clone();
        let seen = match store.read(read).await {
            Ok(seen) => seen,
            Err(error) => return tracing::warn!(%error, "a live page could not look at its requests"),
        };
        self.board.were_refused(seen.refused);
        let gone: Vec<Id<Req>> = self.board.compare(seen.running);
        if gone.is_empty() {
            return;
        }
        let ended =
            store.read(move |c| gone.iter().map(|id| facts::request_of(c, user, *id)).collect::<Result<Vec<_>, _>>());
        let now = self.now();
        for row in ended.await.unwrap_or_default().into_iter().flatten() {
            self.board.finished(row, now);
        }
    }
}

/// Ready when somebody ends this session or stops everything of this customer from now on.
async fn when_ended(store: &Store, visit: &Visit) -> Ended {
    let signals = store.signals().await;
    let (session, user) = (visit.session.as_str().to_owned(), visit.customer.id);
    Box::pin(async move {
        // Without signals the look at the session with every sign of life remains.
        let Ok(mut signals) = signals else { return pending().await };
        loop {
            match signals.next().await.map(|signal| signal.stop) {
                Ok(Stop::Session(id)) if id == session => return,
                Ok(Stop::User(id)) if id == user => return,
                Ok(_) => {}
                Err(_) => return pending().await,
            }
        }
    })
}
