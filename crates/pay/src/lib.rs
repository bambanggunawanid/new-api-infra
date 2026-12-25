//! Orders, payment providers, top-up codes (40-payments.md).
//!
//! ```text
//! start ──► row `created` ──► provider makes a page ──► `pending`
//! callback, customer's look, job, operator ──► one question to the provider ──► apply: one transaction with
//!     the order read again, its new state, the ledger row, the balance and the notice
//! ```
//!
//! Credit is added only when the provider itself, asked with our credentials, says that exactly this order was paid
//! (`Adapters::read`); a callback or a returning browser only starts the question. What does not fit goes to
//! `needs_review`, where [`Pay::decide`] ends it.

mod adapter;
mod apply;
mod arrived;
mod ask;
mod begin;
mod callback;
mod codes;
mod config;
mod contact;
mod decide;
mod error;
mod limits;
mod mask;
mod number;
mod options;
mod order;
mod poll;
mod reconcile;
mod reverse;
mod routes;
mod start;
pub mod state;
mod trail;
mod unknown;

use std::sync::Arc;
use std::time::Duration;

use blance_common::{Job, OrderId, Schedule, Stop};
use blance_store::names::PayProvider;
use blance_store::{Store, StoreError};
use tokio::sync::Semaphore;

pub use adapter::sign::selftest;
pub use adapter::{AdapterError, CallbackAnswer, Channel, Contact};
pub use ask::Outcome;
pub use codes::{CodeBatch, CodeFilter, NewCodes, Redeemed, TopupCode, close_code_again};
pub use config::{Config, TRIPAY_CHANNELS};
pub use decide::{Decision, Message, OrderFile};
pub use error::PayError;
pub use options::{CRYPTO_NOTICE, MethodOption, PayOptions, Visitor};
pub use order::{Failure, Order, Review};
pub use poll::PollReport;
pub use reconcile::{ReconcileReport, ask_for_reconcile, is_waiting_for_reconcile};
pub use routes::routes;
pub use start::NewOrder;
pub use trail::OrderEvent;
pub use unknown::UnknownPayment;

use adapter::Adapters;
use limits::{Turns, Window};
use options::ChannelCache;

/// What this crate needs.
pub struct Deps {
    pub store: Store,
    pub config: Config,
    /// A payment that has begun is finished also when the customer's browser goes away or the server stops.
    pub stop: Stop,
}

/// Payments. One in a process, shared by all doors.
pub struct Pay {
    store: Store,
    config: Config,
    stop: Stop,
    adapters: Vec<Adapters>,
    channels: ChannelCache,
    turns: Turns,
    /// Attempts to start a payment, by customer.
    attempts: Window,
    /// Looks at a payment, by customer.
    looks: Window,
    /// Questions to providers because a customer looks at a payment.
    questions: Semaphore,
    /// Callbacks being worked on.
    callbacks: Semaphore,
}

impl Pay {
    /// Connects the providers. Nothing is sent yet.
    pub fn new(deps: Deps) -> Result<Arc<Self>, AdapterError> {
        let Deps { store, config, stop } = deps;
        let adapters = Adapters::connect(&config, store.clock())?;
        let minutes = |n: u64| Duration::from_secs(n * 60);
        Ok(Arc::new(Self {
            adapters,
            store,
            config,
            stop,
            channels: ChannelCache::default(),
            turns: Turns::default(),
            attempts: Window::new(40, minutes(10)),
            looks: Window::new(120, minutes(1)),
            questions: Semaphore::new(4),
            callbacks: Semaphore::new(256),
        }))
    }

    /// The settings it was built with.
    pub const fn config(&self) -> &Config {
        &self.config
    }

    /// The connection to a provider, also when it takes no new payments (PAR-230).
    pub(crate) fn adapter(&self, provider: PayProvider) -> Option<&Adapters> {
        self.adapters.iter().find(|a| a.name() == provider)
    }

    /// The work the server does regularly.
    pub fn jobs(self: &Arc<Self>) -> Vec<Job> {
        let minute = Schedule::Every(Duration::from_secs(60));
        let (checks, silence, reconcile) = (Arc::clone(self), Arc::clone(self), Arc::clone(self));
        vec![
            Job::active(poll::JOB, minute, move |_| {
                let pay = Arc::clone(&checks);
                async move { pay.poll_due().await.verdict() }
            }),
            // Everywhere: the server that should ask the providers may be the one that hangs.
            Job::everywhere("payments_silent", minute, move |_| {
                let pay = Arc::clone(&silence);
                async move { pay.watch_silence().await.map_err(|error| error.to_string()) }
            }),
            Job::active("payments_reconcile", minute, move |_| {
                let pay = Arc::clone(&reconcile);
                async move { pay.reconcile_when_asked().await }
            }),
        ]
    }

    /// Writes something that must not be lost because the database was busy for a moment.
    async fn write_surely<T, F>(&self, order: OrderId, write: F) -> Result<T, PayError>
    where
        T: Send + 'static,
        F: Fn(&blance_store::Tx) -> Result<T, PayError> + Clone + Send + 'static,
    {
        let mut pause = Duration::from_millis(50);
        loop {
            let again = write.clone();
            match self.store.write(move |tx| again(tx)).await {
                Err(PayError::Busy) if pause < Duration::from_secs(2) => {
                    tracing::warn!(%order, "the database is busy, trying again");
                    tokio::time::sleep(pause).await;
                    pause *= 2;
                }
                done => return done,
            }
        }
    }

    /// Tells the operators, once a day, about trouble that ends only when somebody repairs it: a provider that sends us
    /// elsewhere (35-security.md 1), or does not accept our key or our address.
    async fn note_trouble(&self, provider: PayProvider, error: &AdapterError) {
        let (kind, what) = if error.is_redirect {
            ("redirect", "answers with another address. It is not followed, and payments there do not work.")
        } else if error.refuses_us() {
            (
                "refused",
                "refuses our key or our address. No payment there is checked or credited. Repair it, then compare the payments since that time.",
            )
        } else {
            return;
        };
        let told = self.store.write(move |tx| {
            let day = blance_common::wib::day_start(tx.now()).get();
            tx.alert(format!("{kind}:{provider}:{day}"), format!("{provider} {what}"));
            Ok::<_, StoreError>(())
        });
        if let Err(error) = told.await {
            tracing::error!(%error, "an alert could not be written");
        }
    }
}
