//! Which provider may be asked now: the breaker for connections that fail, the pause after trouble with the owner's
//! account, and routes that a provider does not know. All of it lives in memory; what the operator must see is also
//! written to the database by [`trouble`](crate::trouble).
//!
//! The breaker counts connections and never requests: one connection can carry eighty of them, and one customer can send
//! as many as he likes that end badly (35-security.md 1).

use std::collections::HashMap;
use std::fmt::Display;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use blance_common::Ms;
use tokio::time::Instant;

use crate::time::Timer;

/// Failed connections in a row that open the breaker.
const FAILURES: u32 = 5;
const OPEN: Duration = Duration::from_secs(10);
const LONGEST_OPEN: Duration = Duration::from_secs(5 * 60);
const PAUSE: Duration = Duration::from_secs(60);
const LONGEST_PAUSE: Duration = Duration::from_secs(15 * 60);
/// How long a route is left out after the provider said that it does not know the model.
const SKIP: Duration = Duration::from_secs(10 * 60);

/// Why a provider is not asked now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Closed {
    /// Its connections fail.
    Unreachable(Duration),
    /// The owner's account there cannot pay or is on hold.
    Account(Duration),
}

impl Closed {
    /// How long that lasts.
    pub const fn time(self) -> Duration {
        match self {
            Self::Unreachable(time) | Self::Account(time) => time,
        }
    }
}

/// How one provider is doing.
#[derive(Debug)]
pub(crate) struct Health {
    name: String,
    timer: Timer,
    state: Mutex<State>,
}

#[derive(Debug, Default)]
struct State {
    breaker: Rest,
    lost_in_a_row: u32,
    last_loss: Option<Loss>,
    account: Rest,
    skipped: HashMap<i64, Instant>,
    /// The last request that passed, and the last trouble of any kind.
    last_ok: Option<Instant>,
    last_error: Option<(Instant, String)>,
}

/// A connection that failed.
#[derive(Clone, Copy, Debug)]
struct Loss {
    at: Instant,
    /// It could not even be opened.
    was_new: bool,
}

/// A time of rest that doubles with every repetition.
#[derive(Clone, Copy, Debug, Default)]
struct Rest {
    until: Option<Instant>,
    length: Duration,
}

impl Rest {
    fn begin(&mut self, now: Instant, first: Duration, longest: Duration) -> Duration {
        // Requests that ran at the same time report the same trouble. It counts once.
        if let Some(left) = self.left(now) {
            return left;
        }
        self.length = if self.length.is_zero() { first } else { (self.length * 2).min(longest) };
        self.until = Some(now + self.length);
        self.length
    }

    fn left(&self, now: Instant) -> Option<Duration> {
        self.until.map(|until| until.saturating_duration_since(now)).filter(|left| !left.is_zero())
    }
}

impl Health {
    /// `name` is that of the provider, for the log.
    pub fn new(name: String, timer: Timer) -> Self {
        Self { name, timer, state: Mutex::default() }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The time by which all of this is counted.
    pub fn now(&self) -> Instant {
        self.timer.now()
    }

    /// Why this provider must not be asked now. `None`: it may.
    pub fn closed(&self) -> Option<Closed> {
        let (now, state) = (self.now(), self.state());
        let unreachable = state.breaker.left(now).map(Closed::Unreachable);
        unreachable.or_else(|| state.account.left(now).map(Closed::Account))
    }

    /// No connection could be opened, and none is open.
    pub fn unreachable(&self, why: &dyn Display) {
        self.lose(why, true);
    }

    /// A connection broke while requests were waiting on it. `opened`: one that is older than the last loss went down
    /// together with that one, so both count once.
    pub fn broke(&self, opened: Instant, why: &dyn Display) {
        let is_counted = self.state().last_loss.is_some_and(|loss| opened < loss.at);
        if is_counted { self.note(why) } else { self.lose(why, false) }
    }

    fn lose(&self, why: &dyn Display, was_new: bool) {
        self.note(why);
        let (now, mut state) = (self.now(), self.state());
        state.last_loss = Some(Loss { at: now, was_new });
        state.lost_in_a_row = state.lost_in_a_row.saturating_add(1);
        if state.lost_in_a_row >= FAILURES && state.breaker.left(now).is_none() {
            let rest = state.breaker.begin(now, OPEN, LONGEST_OPEN);
            let (provider, seconds) = (&self.name, rest.as_secs());
            tracing::error!(provider, seconds, "connections to a provider keep failing; it rests for a while");
        }
    }

    /// Something went wrong that counts for nobody but the request it happened to. The operator can read it.
    pub fn note(&self, why: &dyn Display) {
        tracing::warn!(provider = self.name, %why, "trouble with a provider");
        self.state().last_error = Some((self.now(), why.to_string()));
    }

    /// A connection was opened: a row of attempts that failed is over. After connections that broke only an answer shows
    /// that they hold.
    pub fn connected(&self) {
        let mut state = self.state();
        if state.last_loss.is_some_and(|loss| loss.was_new) {
            (state.lost_in_a_row, state.breaker) = (0, Rest::default());
        }
    }

    /// The provider answered, whatever it said: its connections work.
    pub fn answered(&self) {
        let mut state = self.state();
        (state.lost_in_a_row, state.breaker) = (0, Rest::default());
    }

    /// A request passed. `true`: that ends a pause because of the owner's account.
    pub fn passed(&self) -> bool {
        let mut state = self.state();
        state.last_ok = Some(self.now());
        let was_paused = state.account.until.is_some();
        state.account = Rest::default();
        was_paused
    }

    /// The owner's account has a problem. Returns how long the provider rests, and whether the rest has just begun.
    pub fn account_trouble(&self, why: &str) -> (Duration, bool) {
        let (now, mut state) = (self.now(), self.state());
        state.last_error = Some((now, why.to_owned()));
        let is_new = state.account.left(now).is_none();
        (state.account.begin(now, PAUSE, LONGEST_PAUSE), is_new)
    }

    /// The provider does not know the model of this route. `true`: that is new.
    pub fn skip(&self, route: i64) -> bool {
        let (now, mut state) = (self.now(), self.state());
        state.skipped.retain(|_, until| *until > now);
        state.skipped.insert(route, now + SKIP).is_none()
    }

    /// Whether this route is left out now.
    pub fn is_skipped(&self, route: i64) -> bool {
        self.state().skipped.get(&route).is_some_and(|until| *until > self.now())
    }

    /// When a request passed the last time, and the last trouble, on the clock whose time is `clock` now.
    pub fn last(&self, clock: Ms) -> (Option<Ms>, Option<(Ms, String)>) {
        let (now, state) = (self.now(), self.state());
        let on_clock = |at: Instant| clock.minus(now.saturating_duration_since(at));
        (state.last_ok.map(on_clock), state.last_error.as_ref().map(|(at, why)| (on_clock(*at), why.clone())))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::*;

    const SECOND: Duration = Duration::from_secs(1);

    /// A provider, and the hand that moves its time by whole seconds.
    fn provider() -> (Health, impl Fn(u64)) {
        let moved = Arc::new(AtomicU64::new(0));
        let hands = moved.clone();
        let timer = Timer::new(Some(Arc::new(move || Duration::from_secs(hands.load(Ordering::SeqCst)))));
        (Health::new("x".to_owned(), timer), move |seconds| {
            moved.fetch_add(seconds, Ordering::SeqCst);
        })
    }

    /// The rest that is left, in seconds that have begun.
    fn rest(health: &Health) -> Option<u128> {
        health.closed().map(|closed| closed.time().as_millis().div_ceil(1_000))
    }

    #[test]
    fn relay_5_5_five_failed_connections_in_a_row_open_the_breaker_and_it_doubles() {
        let (health, later) = provider();
        for _ in 0..4 {
            health.unreachable(&"x");
        }
        // One answer in between begins the count again.
        health.answered();
        for n in 1..=5 {
            assert_eq!(rest(&health), None, "{n}");
            health.unreachable(&"x");
        }
        for wait in [10, 20, 40, 80, 160, 300, 300] {
            assert!(matches!(health.closed(), Some(Closed::Unreachable(_))));
            assert_eq!(rest(&health), Some(wait.into()));
            health.unreachable(&"x");
            assert_eq!(rest(&health), Some(wait.into()), "it is open already");
            later(wait);
            assert_eq!(rest(&health), None);
            health.unreachable(&"x");
        }
        health.answered();
        assert_eq!(rest(&health), None);
    }

    #[test]
    fn relay_5_5_a_connection_that_opens_ends_a_row_of_failed_attempts() {
        let (health, _) = provider();
        for _ in 0..5 {
            health.unreachable(&"x");
        }
        assert!(health.closed().is_some());
        health.connected();
        assert_eq!(health.closed(), None, "nobody has to wait any longer");
        // One that opens and then breaks under its requests every time is no better than none.
        for n in 1..=5 {
            assert_eq!(health.closed(), None, "{n}");
            let opened = health.now();
            health.connected();
            health.broke(opened, &"x");
        }
        assert!(health.closed().is_some());
        health.connected();
        assert!(health.closed().is_some(), "only an answer shows that it holds");
    }

    #[test]
    fn relay_5_5_connections_that_go_down_together_count_once() {
        let (health, _) = provider();
        let opened = health.now();
        for _ in 0..20 {
            health.broke(opened, &"x");
        }
        assert_eq!(health.closed(), None);
        // Trouble of single requests counts for nobody.
        for _ in 0..20 {
            health.note(&"no answer in time");
        }
        assert_eq!(health.closed(), None);
        assert_eq!(health.last(Ms::new(5_000)).1.unwrap().1, "no answer in time");
    }

    #[test]
    fn security_1_trouble_with_the_owners_account_pauses_60_seconds_doubling_to_15_minutes() {
        let (health, later) = provider();
        for (at, wait) in [60, 120, 240, 480, 900, 900].into_iter().enumerate() {
            assert_eq!(health.account_trouble("x"), (wait * SECOND, true), "{at}");
            assert!(!health.account_trouble("x").1, "a second report in the same pause");
            assert_eq!(rest(&health), Some(wait.into()));
            later(wait.into());
        }
        assert!(health.passed());
        assert!(!health.passed());
        assert_eq!(health.account_trouble("y"), (60 * SECOND, true));
        later(3);
        let (ok, error) = health.last(Ms::new(10_000));
        assert!(ok.is_some_and(|at| (6_900..=7_000).contains(&at.get())), "{ok:?}");
        assert!(error.is_some_and(|(at, why)| (6_900..=7_000).contains(&at.get()) && why == "y"));
    }

    #[test]
    fn security_1_an_unknown_model_leaves_out_its_route_for_ten_minutes() {
        let (health, later) = provider();
        assert!(health.skip(7));
        assert!(!health.skip(7));
        later(599);
        assert!(health.is_skipped(7) && !health.is_skipped(8));
        assert_eq!(health.closed(), None, "other models of this provider go on");
        later(2);
        assert!(!health.is_skipped(7));
    }
}
