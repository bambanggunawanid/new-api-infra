//! Our own server, as the bot sees it: two addresses, of which one is active. They change places in every deploy.

use std::future::Future;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use blance_client::{Error, Http, Inside};
use tokio::time::Instant;

use crate::Config;

/// How long the last answer to "are you active?" counts.
const FRESH: Duration = Duration::from_secs(5);
/// A server that has just gone away may not even refuse. The other one must not wait for it.
const PATIENCE: Duration = Duration::from_secs(3);

/// Finds the active server and stays with it until it refuses.
#[derive(Clone)]
pub struct Server(Arc<Doors>);

struct Doors {
    all: Vec<Inside>,
    now: Mutex<Option<(usize, Instant)>>,
}

impl Server {
    pub fn new(http: &Http, config: &Config) -> Self {
        let all = config.servers.iter().map(|base| Inside::new(http, base.clone(), config.service_token.clone()));
        Self(Arc::new(Doors { all: all.collect(), now: Mutex::new(None) }))
    }

    /// The server that is active now.
    ///
    /// # Errors
    /// [`Error::Unreachable`]: neither says that it is.
    pub async fn active(&self) -> Result<Inside, Error> {
        let known = *self.0.now.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((at, asked)) = known {
            if asked.elapsed() < FRESH {
                return Ok(self.0.all[at].clone());
            }
            if self.is_active(at).await {
                return Ok(self.0.all[at].clone());
            }
        }
        for at in 0..self.0.all.len() {
            if self.is_active(at).await {
                return Ok(self.0.all[at].clone());
            }
        }
        self.forget();
        Err(Error::Unreachable("the server".to_owned()))
    }

    async fn is_active(&self, at: usize) -> bool {
        let answer = tokio::time::timeout(PATIENCE, self.0.all[at].ready()).await;
        let is_active = answer.is_ok_and(|ready| ready.is_ok_and(|ready| ready.active));
        if is_active {
            *self.0.now.lock().unwrap_or_else(PoisonError::into_inner) = Some((at, Instant::now()));
        }
        is_active
    }

    /// Looks for the active server anew next time.
    pub fn forget(&self) {
        *self.0.now.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }

    /// Asks the active server. When it certainly did nothing, because it is gone or just gave its work away, the other one is
    /// asked.
    pub async fn ask<T, F, R>(&self, question: F) -> Result<T, Error>
    where
        F: Fn(Inside) -> R,
        R: Future<Output = Result<T, Error>>,
    {
        let error = match question(self.active().await?).await {
            Ok(answer) => return Ok(answer),
            Err(error) => error,
        };
        if !has_moved(&error) {
            return Err(error);
        }
        self.forget();
        question(self.active().await?).await
    }
}

/// Nothing was done, and another server may do it.
pub fn has_moved(error: &Error) -> bool {
    matches!(error, Error::Unreachable(_)) || error.refused().is_some_and(|r| r.status == 503 && r.known().is_some())
}

/// The server answered that there is no such thing.
pub fn is_unknown(error: &Error) -> bool {
    error.refused().is_some_and(|r| r.status == 404)
}
