//! The account API `/api/v1`, sign-in for programs `/oauth/…`, and the internal door for the bot (60-clients.md 7 and 11).
//!
//! Every address stands in one of two tables, [`account::routes`] with [`oauth::routes`], and [`bot::routes`], together with
//! what a caller needs there and how often they may come. One function checks that before the handler runs, and a test
//! walks both tables with every kind of token.
//!
//! ```text
//! complete   takes cookies away, gives the call a number, writes errors and the headers that every answer has
//!   guard    calls from one network, the token and its scope, the limit of the route
//!     handler
//! ```
//!
//! [`Api::new`] makes the handle, [`public`] and [`internal`] the two routers. The server puts a
//! [`blance_common::Network`] into the extensions of every request at the public door. There are no jobs.

use std::sync::Arc;

use axum::Router;
use blance_accounts::Accounts;
use blance_relay::Relay;
use blance_store::Store;

pub mod account;
mod answer;
pub mod bot;
mod config;
mod door;
mod keys;
mod limits;
mod live;
pub mod oauth;
mod read;
mod table;

pub use config::{Config, Pace};
pub use limits::Limit;
pub use table::{Need, Route};

/// What this crate needs.
pub struct Deps {
    pub store: Store,
    pub accounts: Arc<Accounts>,
    /// Answers the chat in Telegram.
    pub relay: Arc<Relay>,
    pub config: Config,
}

/// The account API and the bot's door. One in a process.
pub struct Api {
    store: Store,
    accounts: Arc<Accounts>,
    relay: Arc<Relay>,
    config: Config,
    limits: limits::Limits,
}

impl Api {
    pub fn new(deps: Deps) -> Arc<Self> {
        let Deps { store, accounts, relay, config } = deps;
        Arc::new(Self { store, accounts, relay, config, limits: limits::Limits::default() })
    }
}

/// `/api/v1/…` and `/oauth/…`, for the host of the website. Everything else is left to other routers.
pub fn public(api: Arc<Api>) -> Router {
    let mut routes = account::routes();
    routes.extend(oauth::routes());
    table::router(api, door::Side::Outside, routes, &["/api/v1", "/api/v1/", "/api/v1/{*rest}", "/oauth/{*rest}"])
}

/// `/internal/…` and the chat of Telegram users. Only for the listener that nobody but the bot can reach.
pub fn internal(api: Arc<Api>) -> Router {
    table::router(api, door::Side::Inside, bot::routes(), &["/", "/{*rest}"])
}
