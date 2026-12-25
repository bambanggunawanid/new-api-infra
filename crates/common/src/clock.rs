use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// A moment: milliseconds since 1970, UTC. In the database a number, in JSON an RFC 3339 text.
#[derive(Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Ms(i64);

impl Ms {
    pub const fn new(millis: i64) -> Self {
        Self(millis)
    }

    pub const fn get(self) -> i64 {
        self.0
    }

    #[must_use]
    pub fn plus(self, time: Duration) -> Self {
        Self(self.0.saturating_add(millis(time)))
    }

    #[must_use]
    pub fn minus(self, time: Duration) -> Self {
        Self(self.0.saturating_sub(millis(time)))
    }

    /// Time that has passed since `earlier`; zero when `earlier` is in the future.
    pub fn since(self, earlier: Self) -> Duration {
        Duration::from_millis(u64::try_from(self.0.saturating_sub(earlier.0)).unwrap_or(0))
    }

    /// `2026-12-23T07:43:52.123Z`
    pub fn rfc3339(self) -> String {
        jiff::Timestamp::from_millisecond(self.0).map_or_else(|_| self.0.to_string(), |t| format!("{t:.3}"))
    }

    pub fn parse(text: &str) -> Option<Self> {
        text.parse::<jiff::Timestamp>().ok().map(|t| Self(t.as_millisecond()))
    }
}

fn millis(time: Duration) -> i64 {
    i64::try_from(time.as_millis()).unwrap_or(i64::MAX)
}

impl fmt::Display for Ms {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.rfc3339())
    }
}

impl fmt::Debug for Ms {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Ms({})", self.rfc3339())
    }
}

impl Serialize for Ms {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Ms {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        Self::parse(&text).ok_or_else(|| D::Error::custom("not a time such as 2026-12-23T07:43:52Z"))
    }
}

/// Where the time comes from. Tests set it; nothing else in the program asks the system.
pub trait Clock: Send + Sync + 'static {
    fn now(&self) -> Ms;
}

pub type SharedClock = Arc<dyn Clock>;

#[derive(Clone, Copy, Debug, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> Ms {
        Ms(millis(SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default()))
    }
}

/// A clock that stands still until a test moves it. Clones share the same hands.
#[derive(Clone, Debug)]
pub struct TestClock(Arc<AtomicI64>);

impl TestClock {
    pub fn new(start: Ms) -> Self {
        Self(Arc::new(AtomicI64::new(start.0)))
    }

    pub fn set(&self, now: Ms) {
        self.0.store(now.0, Ordering::SeqCst);
    }

    pub fn advance(&self, time: Duration) {
        self.0.fetch_add(millis(time), Ordering::SeqCst);
    }
}

impl Default for TestClock {
    /// Wednesday 23 December 2026, 14:00 WIB.
    fn default() -> Self {
        Self::new(Ms(1_798_009_200_000))
    }
}

impl Clock for TestClock {
    fn now(&self) -> Ms {
        Ms(self.0.load(Ordering::SeqCst))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_are_text_in_json_and_keep_their_milliseconds() {
        let at = Ms::new(1_798_009_200_123);
        assert_eq!(serde_json::to_string(&at).unwrap(), "\"2026-12-23T07:00:00.123Z\"");
        assert_eq!(serde_json::from_str::<Ms>("\"2026-12-23T07:00:00.123Z\"").unwrap(), at);
        assert_eq!(serde_json::from_str::<Ms>("\"2026-12-23T14:00:00.123+07:00\"").unwrap(), at);
        assert!(serde_json::from_str::<Ms>("\"yesterday\"").is_err());
        assert!(serde_json::from_str::<Ms>("17").is_err());
    }

    #[test]
    fn time_never_runs_backwards_into_a_negative_duration() {
        assert_eq!(Ms::new(5).since(Ms::new(9)), Duration::ZERO);
        assert_eq!(Ms::new(9).since(Ms::new(5)), Duration::from_millis(4));
        assert_eq!(Ms::new(i64::MAX).plus(Duration::from_secs(1)).get(), i64::MAX);
    }

    #[test]
    fn a_test_clock_moves_only_when_told() {
        let clock = TestClock::default();
        let shared: SharedClock = Arc::new(clock.clone());
        assert_eq!(shared.now().rfc3339(), "2026-12-23T07:00:00.000Z");
        clock.advance(Duration::from_secs(60));
        assert_eq!(shared.now().rfc3339(), "2026-12-23T07:01:00.000Z");
        clock.set(Ms::new(0));
        assert_eq!(shared.now(), Ms::new(0));
    }

    #[test]
    fn the_system_clock_is_later_than_the_day_this_was_written() {
        assert!(SystemClock.now() > Ms::new(1_700_000_000_000));
    }
}
