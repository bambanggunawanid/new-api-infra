//! Providers: the makers of the models, as seen from here. Connections, health, and what each of them can do.

mod address;
mod dial;
mod health;
mod http2;
mod options;
mod pieces;
mod pool;
mod warm;

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use blance_common::{ProviderId, Stop};
use blance_store::catalogue::{Catalogue, Provider};
use blance_store::names::{ProviderState, Wire};
use http::{Request, Response};
use rustls::RootCertStore;
use tokio::time::Instant;

pub(crate) use address::{BadAddress, Target};
pub(crate) use dial::{DialError, public_roots};
pub use health::Closed;
pub(crate) use health::Health;
pub(crate) use options::{Options, Profiles};
pub use options::{PROVIDER_OPTIONS, check_options};
pub(crate) use pieces::{Arriving, Pieces};

use dial::{Dialer, Road};
use pool::Pool;
use warm::{Line, Warm};

use crate::ask::{Listed, Tried};
use crate::time::Timer;

/// How this server names itself to providers. Never somebody else's name.
pub(crate) const USER_AGENT: &str = concat!("blance-server/", env!("CARGO_PKG_VERSION"));

/// Why no answer came.
#[derive(Clone, Debug, thiserror::Error)]
pub(crate) enum SendError {
    /// Nothing left this server.
    #[error("no connection: {0}")]
    NoConnection(DialError),
    /// The connection broke before an answer, or the provider ended this one request. Nobody knows how far it came, so it
    /// is never sent again.
    #[error("the request got no answer: {0}")]
    Broken(String),
    /// The provider took longer than we wait. Its connection is not to blame.
    #[error("the request got no answer within {} seconds", .0.as_secs())]
    TooSlow(Duration),
}

/// Runs the tasks of the HTTP library where they end with us.
#[derive(Clone)]
pub(crate) struct Tasks(pub Stop);

impl<F: Future<Output = ()> + Send + 'static> hyper::rt::Executor<F> for Tasks {
    fn execute(&self, task: F) {
        self.0.spawn(task);
    }
}

/// The time a request waited for a connection, in microseconds. 0: it was there.
fn waited(began: Instant) -> u64 {
    // Choosing one takes less than this.
    let time = u64::try_from(began.elapsed().as_micros()).unwrap_or(u64::MAX);
    if time < 200 { 0 } else { time }
}

/// One provider: its connections and how it is doing.
pub(crate) struct Upstream {
    pub id: ProviderId,
    pub name: String,
    pub is_openai: bool,
    pub target: Arc<Target>,
    base_url: String,
    warm: Arc<Warm>,
    pool: Pool,
    dials: Arc<AtomicU64>,
    pub health: Arc<Health>,
    /// When each key was last tried, and what came of it. Also keeps two requests from trying the same one at once.
    pub tried_keys: Mutex<HashMap<i64, Arc<tokio::sync::Mutex<Option<Tried>>>>>,
    /// The models it lists, when somebody had to know.
    pub listed: tokio::sync::Mutex<Option<Listed>>,
    last_sent: Mutex<Instant>,
    stop: Stop,
}

impl Upstream {
    fn new(
        provider: &Provider,
        dialer: Dialer,
        timer: Timer,
        trust_this_machine: bool,
    ) -> Result<Arc<Self>, BadAddress> {
        let target = Arc::new(Target::parse(&provider.base_url, trust_this_machine)?);
        let (dials, stop) = (Arc::new(AtomicU64::new(0)), Stop::new());
        let health = Arc::new(Health::new(provider.name.clone(), timer.clone()));
        let road = Road {
            dialer,
            target: target.clone(),
            health: health.clone(),
            timer,
            stop: stop.clone(),
            dials: dials.clone(),
        };
        let warm = Warm::new(road.clone());
        if target.is_https {
            warm.start();
        }
        Ok(Arc::new(Self {
            id: provider.id,
            name: provider.name.clone(),
            is_openai: provider.wire == Wire::OpenAi,
            base_url: provider.base_url.clone(),
            warm,
            pool: Pool::new(road),
            target,
            dials,
            last_sent: Mutex::new(health.now()),
            health,
            tried_keys: Mutex::default(),
            listed: tokio::sync::Mutex::default(),
            stop,
        }))
    }

    /// The format it speaks.
    pub const fn wire(&self) -> Wire {
        if self.is_openai { Wire::OpenAi } else { Wire::Anthropic }
    }

    /// The full address of `path`, which begins with `/v1/`.
    pub fn url(&self, path: &str) -> String {
        self.target.at(path, self.is_openai)
    }

    /// Sends a request and waits for the status. The number is the time it waited for a connection, in microseconds.
    pub async fn send(&self, request: Request<Pieces>) -> Result<(Response<Arriving>, u64), SendError> {
        *self.last_sent.lock().unwrap_or_else(PoisonError::into_inner) = self.health.now();
        let sent = self.send_now(request).await;
        match &sent {
            Ok(_) => self.health.answered(),
            // What failed on the way to a connection was noted there.
            Err(SendError::NoConnection(_)) => {}
            Err(error) => self.health.note(error),
        }
        sent
    }

    async fn send_now(&self, mut request: Request<Pieces>) -> Result<(Response<Arriving>, u64), SendError> {
        let began = Instant::now();
        for _ in 0..3 {
            let line = if self.target.is_https {
                self.warm.line().await.map_err(SendError::NoConnection)?
            } else {
                Line::Http1
            };
            let connect = waited(began);
            match line {
                Line::Http1 => {
                    let response = self.pool.send(request).await?;
                    return Ok((response.map(|body| Arriving::new(body, None)), connect));
                }
                Line::Http2(lease, sender) => match http2::send(sender, request).await {
                    Ok(response) => return Ok((response.map(|body| Arriving::new(body, Some(lease))), connect)),
                    // It never left, because that connection was closing. Another one takes it.
                    Err((_, Some(back))) => request = back,
                    Err((error, None)) => return Err(error),
                },
            }
        }
        Err(SendError::NoConnection(DialError::Http("three connections closed at once".to_owned())))
    }

    /// How long nothing was sent.
    pub fn quiet_for(&self) -> Duration {
        let last = *self.last_sent.lock().unwrap_or_else(PoisonError::into_inner);
        self.health.now().saturating_duration_since(last)
    }

    /// Open connections that are kept warm; 0 for a provider without HTTP/2.
    pub fn connections(&self) -> usize {
        self.warm.connections()
    }

    pub fn is_http1(&self) -> bool {
        !self.target.is_https || self.warm.is_http1()
    }

    /// Connections that were ever opened, or tried.
    pub fn dials(&self) -> u64 {
        self.dials.load(Ordering::Relaxed)
    }
}

impl Drop for Upstream {
    fn drop(&mut self) {
        self.stop.now();
    }
}

/// All providers that are used now.
pub(crate) struct Providers {
    dialer: Dialer,
    timer: Timer,
    trust_this_machine: bool,
    known: Mutex<HashMap<ProviderId, Arc<Upstream>>>,
}

impl Providers {
    pub fn new(roots: RootCertStore, trust_this_machine: bool, timer: Timer) -> Result<Self, rustls::Error> {
        let dialer = Dialer::new(roots, trust_this_machine)?;
        Ok(Self { dialer, timer, trust_this_machine, known: Mutex::default() })
    }

    /// The connections to a provider. A new address means new ones, and a clean record.
    pub fn get(&self, provider: &Provider) -> Result<Arc<Upstream>, BadAddress> {
        let mut known = self.known.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(upstream) = known.get(&provider.id)
            && upstream.base_url == provider.base_url
            && upstream.name == provider.name
        {
            return Ok(upstream.clone());
        }
        let upstream = Upstream::new(provider, self.dialer.clone(), self.timer.clone(), self.trust_this_machine)?;
        known.insert(provider.id, upstream.clone());
        Ok(upstream)
    }

    /// Opens connections to every provider that is on, and closes those to providers that are not used any more.
    /// Running requests keep theirs to the end.
    pub fn refresh(&self, catalogue: &Catalogue) {
        for provider in catalogue.providers.iter().filter(|p| p.state == ProviderState::On) {
            if let Err(error) = self.get(provider) {
                tracing::error!(provider = provider.name, %error, "a provider has an address that cannot be used");
            }
        }
        // A tripped one is still tried once a minute.
        let used = |id: &ProviderId| {
            let provider = catalogue.provider(*id);
            provider.is_some_and(|p| matches!(p.state, ProviderState::On | ProviderState::Tripped))
        };
        self.known.lock().unwrap_or_else(PoisonError::into_inner).retain(|id, _| used(id));
    }

    pub fn all(&self) -> Vec<Arc<Upstream>> {
        self.known.lock().unwrap_or_else(PoisonError::into_inner).values().cloned().collect()
    }

    /// Closes every connection. Only when no request runs any more.
    pub fn close(&self) {
        self.known.lock().unwrap_or_else(PoisonError::into_inner).clear();
    }
}
