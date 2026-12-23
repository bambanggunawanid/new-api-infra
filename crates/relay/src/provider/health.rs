//! Which provider may be asked now: the breaker for lost connections, the pause after trouble with the owner's account,
//! and routes that a provider does not know. All of it lives in memory; what the operator must see is also written to the
//! database by [`trouble`](crate::trouble).

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use blance_common::Ms;
use tokio::time::Instant;

/// Lost connections in a row that open the breaker.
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

#[derive(Debug, Default)]
pub(crate) struct Health(Mutex<State>);

#[derive(Debug, Default)]
struct State {
    breaker: Rest,
    lost_in_a_row: u32,
    account: Rest,
    skipped: HashMap<i64, Instant>,
    /// The last answer of any kind, and the last trouble.
    last_ok: Option<Ms>,
    last_error: Option<(Ms, String)>,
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
    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Why this provider must not be asked now. `None`: it may.
    pub fn closed(&self, now: Instant) -> Option<Closed> {
        let state = self.state();
        let unreachable = state.breaker.left(now).map(Closed::Unreachable);
        unreachable.or_else(|| state.account.left(now).map(Closed::Account))
    }

    /// A connection failed. `true`: the breaker has just opened.
    pub fn lost(&self, now: Instant, at: Ms, why: &str) -> bool {
        let mut state = self.state();
        state.last_error = Some((at, why.to_owned()));
        state.lost_in_a_row = state.lost_in_a_row.saturating_add(1);
        if state.lost_in_a_row < FAILURES || state.breaker.left(now).is_some() {
            return false;
        }
        state.breaker.begin(now, OPEN, LONGEST_OPEN);
        true
    }

    /// The provider answered, whatever it said: its connections work.
    pub fn answered(&self) {
        let mut state = self.state();
        (state.lost_in_a_row, state.breaker) = (0, Rest::default());
    }

    /// A request passed. `true`: that ends a pause because of the owner's account.
    pub fn passed(&self, at: Ms) -> bool {
        let mut state = self.state();
        state.last_ok = Some(at);
        let was_paused = state.account.until.is_some();
        state.account = Rest::default();
        was_paused
    }

    /// The owner's account has a problem. Returns how long the provider rests, and whether the rest has just begun.
    pub fn account_trouble(&self, now: Instant, at: Ms, why: &str) -> (Duration, bool) {
        let mut state = self.state();
        state.last_error = Some((at, why.to_owned()));
        let is_new = state.account.left(now).is_none();
        (state.account.begin(now, PAUSE, LONGEST_PAUSE), is_new)
    }

    /// The provider does not know the model of this route. `true`: that is new.
    pub fn skip(&self, route: i64, now: Instant) -> bool {
        let mut state = self.state();
        state.skipped.retain(|_, until| *until > now);
        state.skipped.insert(route, now + SKIP).is_none()
    }

    pub fn is_skipped(&self, route: i64, now: Instant) -> bool {
        self.state().skipped.get(&route).is_some_and(|until| *until > now)
    }

    /// The last success and the last trouble, for the operator.
    pub fn last(&self) -> (Option<Ms>, Option<(Ms, String)>) {
        let state = self.state();
        (state.last_ok, state.last_error.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AT: Ms = Ms::new(0);
    const SECOND: Duration = Duration::from_secs(1);

    #[test]
    fn relay_5_5_five_lost_connections_in_a_row_open_the_breaker_and_it_doubles() {
        let (health, now) = (Health::default(), Instant::now());
        for _ in 0..4 {
            assert!(!health.lost(now, AT, "x"));
        }
        // One answer in between begins the count again.
        health.answered();
        for n in 1..=5 {
            assert_eq!(health.lost(now, AT, "x"), n == 5);
        }
        assert_eq!(health.closed(now), Some(Closed::Unreachable(10 * SECOND)));
        assert!(!health.lost(now, AT, "x"), "it is open already");
        let mut at = now;
        for wait in [10, 20, 40, 80, 160, 300, 300] {
            at += Duration::from_secs(wait);
            assert_eq!(health.closed(at), None);
            assert!(health.lost(at, AT, "x"), "the first failure after the rest opens it again");
        }
        assert_eq!(health.closed(at), Some(Closed::Unreachable(300 * SECOND)));
        health.answered();
        assert_eq!(health.closed(at), None);
    }

    #[test]
    fn security_1_trouble_with_the_owners_account_pauses_60_seconds_doubling_to_15_minutes() {
        let (health, mut now) = (Health::default(), Instant::now());
        for (at, wait) in [60, 120, 240, 480, 900, 900].into_iter().enumerate() {
            assert_eq!(health.account_trouble(now, AT, "x"), (wait * SECOND, true), "{at}");
            assert!(!health.account_trouble(now + SECOND, AT, "x").1, "a second report in the same pause");
            assert_eq!(health.closed(now).map(Closed::time), Some(wait * SECOND));
            now += wait * SECOND;
        }
        assert!(health.passed(AT));
        assert!(!health.passed(AT));
        assert_eq!(health.account_trouble(now, AT, "x"), (60 * SECOND, true));
        assert_eq!(health.last().1, Some((AT, "x".to_owned())));
    }

    #[test]
    fn security_1_an_unknown_model_leaves_out_its_route_for_ten_minutes() {
        let (health, now) = (Health::default(), Instant::now());
        assert!(health.skip(7, now));
        assert!(!health.skip(7, now + SECOND));
        assert!(health.is_skipped(7, now + 600 * SECOND) && !health.is_skipped(8, now));
        assert!(!health.is_skipped(7, now + 601 * SECOND));
        assert_eq!(health.closed(now), None, "other models of this provider go on");
    }
}
