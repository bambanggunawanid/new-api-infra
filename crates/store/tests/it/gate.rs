//! Makes closures wait together, so that a test decides what lands in one batch.

use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use blance_store::{Store, StoreError};

/// Holds the writer up inside a closure, so that everything queued meanwhile lands in the same batch.
pub struct Gate {
    open: Sender<()>,
    entered: Receiver<()>,
}

impl Gate {
    pub fn shut(store: &Store) -> Self {
        let ((open, wait), (enter, entered)) = (channel(), channel());
        let closure = store.write(move |_| {
            enter.send(()).unwrap();
            wait.recv().unwrap();
            Ok::<_, StoreError>(())
        });
        tokio::spawn(closure);
        Self { open, entered }
    }

    /// Waits until the writer stands at the gate.
    pub async fn reached(self) -> Sender<()> {
        tokio::task::spawn_blocking(move || {
            self.entered.recv().unwrap();
            self.open
        })
        .await
        .unwrap()
    }
}

/// Waits until so many closures are queued behind the gate.
pub async fn queued(store: &Store, waiting: usize) {
    let start = Instant::now();
    while store.queue_length() < waiting && start.elapsed() < Duration::from_secs(5) {
        tokio::task::yield_now().await;
    }
}
