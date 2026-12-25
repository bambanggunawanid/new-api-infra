//! The handle: what the server keeps for the model API, and how it starts and stops.

use std::sync::Arc;
use std::sync::atomic::AtomicI64;
use std::time::Duration;

use blance_common::Stop;
use blance_store::{Store, StoreError};
use tokio::sync::Semaphore;

use crate::Config;
use crate::admit::Guests;
use crate::numbers::Numbers;
use crate::provider::Providers;
use crate::running::Running;
use crate::time::Timer;

/// Requests that this server works on at the same time.
pub(crate) const MOST_IN_FLIGHT: usize = 4_096;

/// To tell the customers of answers that are ended. One who does not read is given five seconds.
const LAST_WORDS: Duration = Duration::from_secs(8);

/// The model API of one server.
pub struct Relay {
    pub(crate) store: Store,
    pub(crate) timer: Timer,
    pub(crate) guests: Guests,
    pub(crate) running: Running,
    pub(crate) providers: Providers,
    /// Places for requests, from the first byte of the head to the last byte of the answer.
    pub(crate) places: Arc<Semaphore>,
    /// One for every two processors: large bodies are read here.
    pub(crate) scanners: Arc<Semaphore>,
    pub(crate) numbers: Numbers,
    /// When the profiles at the providers were last looked at.
    pub(crate) profiles_checked: AtomicI64,
    /// The day on which the operators last heard of a field that nobody knows.
    pub(crate) unknown_field_told: AtomicI64,
    /// One for each running request, and small things that must reach the database.
    pub(crate) tasks: Stop,
}

/// Why the model API could not be set up.
#[derive(Debug, thiserror::Error)]
pub enum StartError {
    #[error("the TLS library refuses our settings: {0}")]
    Tls(#[from] rustls::Error),
    #[error(transparent)]
    Store(#[from] StoreError),
}

impl Relay {
    /// Sets everything up. Nothing runs yet: see [`Relay::start`].
    pub fn new(config: Config, store: Store) -> Result<Arc<Self>, StartError> {
        let timer = config.timer();
        let processors = std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get);
        Ok(Arc::new(Self {
            store,
            guests: Guests::default(),
            running: Running::default(),
            providers: Providers::new(config.roots, config.trust_this_machine, timer.clone())?,
            timer,
            places: Arc::new(Semaphore::new(MOST_IN_FLIGHT)),
            scanners: Arc::new(Semaphore::new((processors / 2).max(1))),
            numbers: Numbers::default(),
            profiles_checked: AtomicI64::new(0),
            unknown_field_told: AtomicI64::new(0),
            tasks: Stop::new(),
        }))
    }

    /// Opens the connections to the providers and begins to listen for stops. Call it before a door opens: a stop that is
    /// sent while the listener is already open must not be missed.
    pub async fn start(self: &Arc<Self>) -> Result<(), StartError> {
        let mut signals = self.store.signals().await?;
        let relay = self.clone();
        // It runs until the last request has ended: a stopping server still has requests that a signal may end.
        self.tasks.spawn(async move {
            loop {
                match signals.next().await {
                    Ok(signal) => {
                        let count = relay.running.stop(&signal.stop);
                        if count > 0 {
                            tracing::info!(what = ?signal.stop, count, "running requests were stopped");
                        }
                    }
                    Err(StoreError::Closed) => return,
                    Err(error) => {
                        tracing::error!(%error, "stops cannot be read");
                        tokio::time::sleep(Duration::from_secs(1)).await;
                    }
                }
            }
        });
        self.providers.refresh(&self.store.catalogue());
        Ok(())
    }

    /// How many requests run now.
    pub fn in_flight(&self) -> usize {
        MOST_IN_FLIGHT - self.places.available_permits()
    }

    /// Waits until no answer runs any more. After `most` the rest is ended: customers get an error event and pay for what
    /// they have received. All of it takes at most 10 seconds longer than `most`. A settlement that cannot be stored is not
    /// waited for: the store does that when it closes. The doors finish at the same time, with a little more time than this,
    /// so that everybody still hears how it ended; the store is closed afterwards. Whoever is in more of a hurry calls this
    /// again with a shorter time: that counts for both. `false`: not everything ended by itself.
    pub async fn drain(&self, most: Duration) -> bool {
        let is_clean = self.timer.within(most, self.is_quiet()).await.is_some();
        if !is_clean {
            tracing::warn!(left = self.running.len(), "requests are ended because the server stops");
            self.running.end_all();
            self.timer.within(LAST_WORDS, self.is_quiet()).await;
        }
        self.providers.close();
        self.tasks.now();
        self.tasks.wait(Duration::from_secs(2)).await;
        is_clean
    }

    async fn is_quiet(&self) {
        while self.running.len() > 0 || self.in_flight() > 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
}

impl std::fmt::Debug for Relay {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Relay(in flight: {})", self.in_flight())
    }
}
