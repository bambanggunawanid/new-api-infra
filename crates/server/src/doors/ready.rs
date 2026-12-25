use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use axum::response::Response;
use blance_store::{Store, StoreError, leases};
use blance_vault::Purpose;
use http::StatusCode;
use serde::{Deserialize, Serialize};

use super::json;

/// Longer than any healthy database takes, shorter than whoever asks waits.
const MOST: Duration = Duration::from_secs(4);

/// Whether this server can work: asked by a deploy before customers are sent here, and by `blancectl watch`.
#[derive(Clone)]
pub struct Ready {
    store: Store,
    is_stopping: Arc<AtomicBool>,
}

/// The answer of `/readyz`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Readiness {
    pub ready: bool,
    /// Whether this server runs the jobs, and knows it.
    pub active: bool,
    pub instance: String,
    /// What is in the way.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
}

impl Ready {
    pub fn new(store: Store) -> Self {
        Self { store, is_stopping: Arc::default() }
    }

    /// From now on no new customers should come here.
    pub fn stop(&self) {
        self.is_stopping.store(true, Ordering::SeqCst);
    }

    pub fn is_stopping(&self) -> bool {
        self.is_stopping.load(Ordering::SeqCst)
    }

    pub async fn look(&self) -> Readiness {
        let problem = if self.is_stopping() {
            Some("the server is stopping".to_owned())
        } else {
            match tokio::time::timeout(MOST, self.try_everything()).await {
                Ok(result) => result.err().map(|error| error.to_string()),
                Err(_) => Some("the database did not answer in time".to_owned()),
            }
        };
        Readiness {
            ready: problem.is_none(),
            active: self.has_the_jobs().await,
            instance: self.store.instance().to_owned(),
            problem,
        }
    }

    /// The server looks once a second. Another one may have been given the jobs since then, so the database is asked too.
    async fn has_the_jobs(&self) -> bool {
        self.store.is_active()
            && matches!(tokio::time::timeout(MOST, self.store.read(leases::is_active)).await, Ok(Ok(true)))
    }

    /// A write that reaches the disk, a value that is sealed and opened again, settings and catalogue.
    async fn try_everything(&self) -> Result<(), StoreError> {
        let renewed = self.store.write(move |tx| {
            let sealed = tx.seal(Purpose::Customer, "ready", b"ready")?;
            if tx.open_sealed(Purpose::Customer, "ready", &sealed)?.expose().as_slice() != b"ready" {
                return Err(StoreError::Unreadable("a value that was just sealed".to_owned()));
            }
            leases::renew(tx)
        });
        if !renewed.await? {
            return Err(StoreError::NotFound("the lease of this server"));
        }
        // On a disk that is nearly full this small write can work while the larger ones of a request do not.
        if self.store.is_failing() {
            return Err(StoreError::Io("the database could not store something in the last seconds".to_owned()));
        }
        self.store.read(|c| Ok::<_, StoreError>((c.settings(), c.catalogue()))).await.map(drop)
    }

    pub(super) async fn answer(self) -> Response {
        let state = self.look().await;
        let status = if state.ready { StatusCode::OK } else { StatusCode::SERVICE_UNAVAILABLE };
        json(status, &serde_json::to_value(&state).unwrap_or_default())
    }
}
