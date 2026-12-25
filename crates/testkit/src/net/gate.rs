use std::sync::Arc;

use tokio::sync::watch;

use super::PATIENCE;

/// A point where a stand-in waits until the test lets it go on. It replaces pauses in tests: the test knows that the
/// point was reached, does its work, and opens the gate.
#[derive(Clone, Debug)]
pub struct Gate(Arc<Inner>);

#[derive(Debug)]
struct Inner {
    reached: watch::Sender<usize>,
    open: watch::Sender<bool>,
}

impl Default for Gate {
    fn default() -> Self {
        Self(Arc::new(Inner { reached: watch::Sender::new(0), open: watch::Sender::new(false) }))
    }
}

impl Gate {
    /// A closed gate.
    pub fn new() -> Self {
        Self::default()
    }

    /// Lets everybody through, now and later.
    pub fn open(&self) {
        self.0.open.send_replace(true);
    }

    /// How many have arrived so far.
    pub fn arrived(&self) -> usize {
        *self.0.reached.borrow()
    }

    /// Returns when somebody has arrived.
    pub async fn reached(&self) {
        self.reached_by(1).await;
    }

    /// Returns when this many have arrived.
    pub async fn reached_by(&self, count: usize) {
        let mut arrivals = self.0.reached.subscribe();
        let arrived = tokio::time::timeout(PATIENCE, arrivals.wait_for(|n| *n >= count)).await;
        assert!(arrived.is_ok(), "only {} of {count} reached the gate within {PATIENCE:?}", self.arrived());
    }

    /// Arrives and waits for the gate to open.
    pub async fn pass(&self) {
        self.0.reached.send_modify(|n| *n += 1);
        // The sender lives as long as `self`, so this only returns when the gate is open.
        let _ = self.0.open.subscribe().wait_for(|open| *open).await;
    }
}
