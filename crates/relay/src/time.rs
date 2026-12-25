//! How long things take.
//!
//! Moments that are stored come from the store's clock. How long something takes is measured with a clock that only
//! runs forward, so a correction of the system's time never ends a stream. A test moves the store's clock; with a
//! [`Skew`] the measurements follow it.

use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll, ready};
use std::time::Duration;

use tokio::time::{Instant, Sleep, sleep_until};

/// How far a test has moved time forward since the start.
pub type Skew = Arc<dyn Fn() -> Duration + Send + Sync>;

/// While a test can move time, everybody who waits looks again this often.
const LOOK: Duration = Duration::from_millis(5);

/// Measures and waits.
#[derive(Clone, Default)]
pub(crate) struct Timer {
    skew: Option<Skew>,
}

impl Timer {
    pub fn new(skew: Option<Skew>) -> Self {
        Self { skew }
    }

    pub fn now(&self) -> Instant {
        Instant::now() + self.skew()
    }

    /// Rings at a moment that was counted from [`Timer::now`].
    pub fn alarm(&self, at: Instant) -> Alarm {
        Alarm { sleep: Box::pin(sleep_until(self.next_look(at))), timer: self.clone(), at }
    }

    pub async fn sleep(&self, time: Duration) {
        self.alarm(self.now() + time).await;
    }

    /// `None`: it took longer than `most`.
    pub async fn within<F: Future>(&self, most: Duration, work: F) -> Option<F::Output> {
        tokio::select! {
            biased;
            value = work => Some(value),
            () = self.sleep(most) => None,
        }
    }

    fn skew(&self) -> Duration {
        self.skew.as_ref().map_or(Duration::ZERO, |skew| skew())
    }

    /// When to look at the time again to be punctual at `at`.
    fn next_look(&self, at: Instant) -> Instant {
        match &self.skew {
            None => at,
            Some(_) => {
                let now = Instant::now();
                (now + at.saturating_duration_since(now + self.skew())).min(now + LOOK)
            }
        }
    }
}

impl std::fmt::Debug for Timer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Timer(skewed: {})", self.skew.is_some())
    }
}

/// One timer that is moved instead of made anew.
#[derive(Debug)]
pub(crate) struct Alarm {
    timer: Timer,
    at: Instant,
    sleep: Pin<Box<Sleep>>,
}

impl Alarm {
    pub fn set(&mut self, at: Instant) {
        self.at = at;
        let look = self.timer.next_look(at);
        self.sleep.as_mut().reset(look);
    }

    /// Moves it forward when `at` is earlier. A later moment is left to whoever hears the alarm: that saves work for
    /// every chunk of a stream.
    pub fn not_after(&mut self, at: Instant) {
        if at < self.at {
            self.set(at);
        }
    }
}

impl Future for Alarm {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<()> {
        loop {
            ready!(self.sleep.as_mut().poll(context));
            if self.timer.now() >= self.at {
                return Poll::Ready(());
            }
            let look = self.timer.next_look(self.at);
            self.sleep.as_mut().reset(look);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::*;

    #[tokio::test]
    async fn an_alarm_follows_a_clock_that_a_test_moves() {
        let moved = Arc::new(AtomicU64::new(0));
        let hands = moved.clone();
        let timer = Timer::new(Some(Arc::new(move || Duration::from_secs(hands.load(Ordering::SeqCst)))));
        let began = timer.now();
        let mut alarm = timer.alarm(began + Duration::from_secs(300));
        assert!(tokio::time::timeout(Duration::from_millis(20), &mut alarm).await.is_err());
        moved.store(301, Ordering::SeqCst);
        tokio::time::timeout(Duration::from_secs(5), &mut alarm).await.unwrap();
        assert!(timer.now() >= began + Duration::from_secs(300));
        // Already past: rings at once.
        alarm.set(began);
        (&mut alarm).await;
    }

    #[tokio::test]
    async fn an_alarm_moves_forward_only_when_asked() {
        let timer = Timer::default();
        let mut alarm = timer.alarm(timer.now() + Duration::from_secs(60));
        alarm.not_after(timer.now() + Duration::from_secs(90));
        assert!(tokio::time::timeout(Duration::from_millis(5), &mut alarm).await.is_err());
        alarm.not_after(timer.now() + Duration::from_millis(5));
        (&mut alarm).await;
        assert_eq!(timer.within(Duration::from_millis(1), std::future::pending::<()>()).await, None);
        assert_eq!(timer.within(Duration::from_secs(5), async { 7 }).await, Some(7));
    }
}
