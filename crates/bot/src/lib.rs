//! The Telegram bots: one for customers, one for the operators' group. One program, two tasks, two tokens.
//!
//! The program has no database, no folder and no open port. It asks the internal listener of our own server and
//! `api.telegram.org`, nobody else. What it remembers (conversations, counters, muted alerts) is in memory, small, and ends.

mod bounded;
mod chat;
mod config;
mod customer;
mod home;
mod ops;
mod post;
mod queue;
mod server;
mod setup;
mod telegram;
#[cfg(feature = "testing")]
pub mod testing;
mod words;

use std::sync::Arc;

use blance_client::{Http, Program};
use blance_common::{SharedClock, Stop};

pub use config::{Config, Times};

/// Why the program cannot start.
#[derive(Debug, thiserror::Error)]
pub enum StartError {
    #[error("the connections cannot be prepared: {0}")]
    Connections(String),
}

/// Starts both bots. They run until [`Stop::now`] is called; then wait with [`Stop::wait`] for the last answers.
pub fn start(config: &Config, clock: SharedClock, stop: &Stop) -> Result<(), StartError> {
    let http = Http::builder(Program::Bot, env!("CARGO_PKG_VERSION")).clock(clock.clone()).build();
    let http = http.map_err(|error| StartError::Connections(error.to_string()))?;
    let home = Arc::new(home::Home::new(server::Server::new(&http, config), clock, stop.clone(), config.times));
    let telegram = |token: &blance_common::Secret<String>| {
        telegram::Telegram::new(&config.telegram, token.clone(), config.times, stop.clone())
            .ok_or_else(|| StartError::Connections("Telegram".to_owned()))
    };
    if let Some(token) = &config.customer_token {
        customer::start(home.clone(), telegram(token)?, config.chat);
    }
    if let Some((token, group)) = &config.operators {
        ops::start(home, telegram(token)?, *group);
    }
    Ok(())
}
