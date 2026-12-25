use std::sync::{Condvar, Mutex, PoisonError};
use std::time::Duration;

use crate::lock::lock;

/// Every read passes here, so that they can be held back for a moment.
///
/// SQLite can begin its log anew only at a moment when nobody reads. When reads overlap all the time there is no such
/// moment, and the log grows without end.
#[derive(Default)]
pub(crate) struct Gate {
    state: Mutex<State>,
    changed: Condvar,
    /// One at a time may shut it.
    turn: Mutex<()>,
}

#[derive(Default)]
struct State {
    inside: usize,
    is_shut: bool,
}

/// A read that has passed the gate. Dropping it says that the read has ended.
pub(crate) struct Inside<'a>(&'a Gate);

impl Gate {
    /// Waits until the gate is open, which takes a fraction of a second at most.
    pub fn enter(&self) -> Inside<'_> {
        let state = lock(&self.state);
        let mut state = self.changed.wait_while(state, |state| state.is_shut).unwrap_or_else(PoisonError::into_inner);
        state.inside += 1;
        Inside(self)
    }

    /// Lets no new read in, waits at most so long for those inside, and then does something. `act` is told whether
    /// everybody has left.
    pub fn while_shut<T>(&self, patience: Duration, act: impl FnOnce(bool) -> T) -> T {
        let _turn = lock(&self.turn);
        let mut state = lock(&self.state);
        state.is_shut = true;
        // Opens it again whatever happens.
        let _open = Open(self);
        let waited = self.changed.wait_timeout_while(state, patience, |state| state.inside > 0);
        let is_empty = waited.unwrap_or_else(PoisonError::into_inner).0.inside == 0;
        act(is_empty)
    }
}

struct Open<'a>(&'a Gate);

impl Drop for Open<'_> {
    fn drop(&mut self) {
        lock(&self.0.state).is_shut = false;
        self.0.changed.notify_all();
    }
}

impl Drop for Inside<'_> {
    fn drop(&mut self) {
        lock(&self.0.state).inside -= 1;
        self.0.changed.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::mpsc::channel;
    use std::time::Instant;

    use super::*;

    #[test]
    fn a_shut_gate_waits_for_those_inside_and_keeps_others_out() {
        let gate = Arc::new(Gate::default());
        let inside = gate.enter();
        let begun = Instant::now();
        assert!(!gate.while_shut(Duration::from_millis(30), |is_empty| is_empty), "somebody is still inside");
        assert!(begun.elapsed() >= Duration::from_millis(30));
        drop(inside);
        let (say, heard) = channel();
        let other = gate.clone();
        let newcomer = gate.while_shut(Duration::from_secs(5), |is_empty| {
            assert!(is_empty);
            let newcomer = std::thread::spawn(move || {
                let _inside = other.enter();
                say.send(()).unwrap();
            });
            assert!(heard.recv_timeout(Duration::from_millis(30)).is_err(), "nobody gets in");
            newcomer
        });
        newcomer.join().unwrap();
        assert!(heard.recv().is_ok());
    }
}
