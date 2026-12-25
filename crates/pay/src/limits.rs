//! What stands between a customer and a provider: limits counted in memory (PAR-201), and one call at a time for each order.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;

use blance_common::{Ms, OrderId};
use tokio::sync::OwnedMutexGuard;

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// At most so many events in any stretch of this length.
pub(crate) struct Window {
    most: usize,
    length: Duration,
    seen: Mutex<HashMap<String, VecDeque<Ms>>>,
}

/// Names counted at once. Above that the quiet ones are forgotten first.
const MOST_NAMES: usize = 20_000;

impl Window {
    pub fn new(most: usize, length: Duration) -> Self {
        Self { most, length, seen: Mutex::default() }
    }

    /// Counts one. The error says how long to wait; what is refused does not count.
    pub fn count(&self, name: &str, now: Ms) -> Result<(), Duration> {
        let begin = now.minus(self.length);
        let mut seen = lock(&self.seen);
        if seen.len() >= MOST_NAMES && !seen.contains_key(name) {
            seen.retain(|_, times| times.back().is_some_and(|last| *last > begin));
            if seen.len() >= MOST_NAMES {
                return Err(Duration::from_secs(1));
            }
        }
        let times = seen.entry(name.to_owned()).or_default();
        while times.front().is_some_and(|first| *first <= begin) {
            times.pop_front();
        }
        if let Some(first) = times.front().filter(|_| times.len() >= self.most) {
            return Err(first.plus(self.length).since(now));
        }
        times.push_back(now);
        Ok(())
    }
}

type Gate = tokio::sync::Mutex<()>;

/// One provider call at a time for each order in this process (PAR-222). Two servers are kept apart by the database.
#[derive(Default)]
pub(crate) struct Turns(Mutex<HashMap<OrderId, Weak<Gate>>>);

impl Turns {
    fn gate(&self, id: OrderId) -> Arc<Gate> {
        let mut gates = lock(&self.0);
        if gates.len() > 1_000 {
            gates.retain(|_, gate| gate.strong_count() > 0);
        }
        if let Some(gate) = gates.get(&id).and_then(Weak::upgrade) {
            return gate;
        }
        let gate = Arc::new(Gate::default());
        gates.insert(id, Arc::downgrade(&gate));
        gate
    }

    /// The turn, when nobody has it.
    pub fn now(&self, id: OrderId) -> Option<OwnedMutexGuard<()>> {
        self.gate(id).try_lock_owned().ok()
    }

    /// The turn, after waiting at most this long.
    pub async fn soon(&self, id: OrderId, most: Duration) -> Option<OwnedMutexGuard<()>> {
        tokio::time::timeout(most, self.gate(id).lock_owned()).await.ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn par_201_a_window_moves_on_and_refusals_do_not_count() {
        let (window, start) = (Window::new(3, Duration::from_secs(60)), Ms::new(1_000_000));
        let at = |seconds: u64| start.plus(Duration::from_secs(seconds));
        for second in [0, 10, 20] {
            assert_eq!(window.count("a", at(second)), Ok(()));
        }
        assert_eq!(window.count("a", at(30)), Err(Duration::from_secs(30)));
        assert_eq!(window.count("b", at(30)), Ok(()), "another customer has a window of their own");
        assert_eq!(window.count("a", at(60)), Ok(()));
        assert_eq!(window.count("a", at(61)), Err(Duration::from_secs(9)));
    }

    #[test]
    fn the_memory_of_a_window_is_bounded() {
        let (window, start) = (Window::new(3, Duration::from_secs(60)), Ms::new(1_000_000));
        for name in 0..MOST_NAMES {
            window.count(&name.to_string(), start).unwrap();
        }
        assert!(window.count("one more", start).is_err());
        assert_eq!(window.count("one more", start.plus(Duration::from_secs(61))), Ok(()));
        assert_eq!(lock(&window.seen).len(), 1, "quiet names are forgotten");
    }

    #[tokio::test]
    async fn par_222_an_order_has_one_turn_and_forgets_it() {
        let (turns, now) = (Turns::default(), Ms::new(1_798_009_200_000));
        let (one, other) = (OrderId::new(now), OrderId::new(now));
        let turn = turns.now(one).unwrap();
        assert!(turns.now(one).is_none() && turns.now(other).is_some());
        assert!(turns.soon(one, Duration::from_millis(1)).await.is_none());
        drop(turn);
        assert!(turns.soon(one, Duration::from_millis(1)).await.is_some());
        for _ in 0..1_100 {
            drop(turns.now(OrderId::new(now)));
        }
        assert!(lock(&turns.0).len() < 1_100, "only turns that somebody has are kept");
    }
}
