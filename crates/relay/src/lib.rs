//! The model API: admission, provider connections, streaming, settlement.
//!
//! ```text
//! door       which path asks for what (20-relay.md 5.2)
//! flow       the order of work for one request: who asks, how much, the body, the provider, the most it can cost (5.3)
//!   admit      keys, limits, bodies        plan      what is sent, and how large it is
//!   route      which provider              reserve   bounding, counting, holding the credit (5.4)
//! exchange   one task for every request: asks a provider, passes the answer on, settles (5.5 to 5.7)
//! provider   warm connections, addresses, breakers (5.9)        ask   small questions of our own
//! trouble    keys that stop working, accounts that cannot pay, models that are gone (35-security.md 1)
//! inside, operator, jobs, profiles   what the other crates call
//! ```
//!
//! A server makes one [`Relay`], calls [`Relay::start`] before a door opens, puts [`routes`] behind a
//! [`listen::Listening`] and runs [`Relay::jobs`]. To stop, the doors finish and the requests end at the same time, and the
//! store is closed last:
//!
//! ```text
//! tokio::join!(door.finish(most + 30 seconds), relay.drain(most));
//! store.close().await
//! ```

mod admit;
mod ask;
mod config;
mod door;
mod exchange;
mod flow;
mod headers;
mod inside;
mod jobs;
pub mod listen;
mod numbers;
mod operator;
mod plan;
pub mod presets;
mod profiles;
mod provider;
mod relay;
mod reserve;
mod route;
mod running;
mod time;
mod trouble;
mod words;

pub use config::Config;
pub use door::routes;
pub use numbers::Speed;
pub use operator::{AskError, Health, Probe, ProviderHealth, RemoteBalance, RemoteModel};
pub use provider::{Closed, PROVIDER_OPTIONS, check_options};
pub use relay::{Relay, StartError};
