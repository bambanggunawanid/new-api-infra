//! API keys, devices, tokens, Telegram links; operators, audit log, switches, the catalogue's writing side, import.
//!
//! * [`keys`]: what a customer does with API keys, on the website or with a token.
//! * [`programs`]: how the command line and the desktop app sign in; personal tokens; what a token may do.
//! * [`telegram`]: links to the bot.
//! * [`operators`]: who runs the service, how they sign in, and the fresh code that dangerous actions need.
//! * [`customers`], [`catalogue`], [`switching`], [`tuning`]: what operators do. Every change writes a line in their log.
//! * [`vaulting`]: the paper copy of the master key, and new data keys. [`import`]: accounts from the old gateway.

mod config;
mod error;
mod events;
mod jobs;
mod seen;
mod standing;
mod text;

pub mod catalogue;
pub mod customers;
pub mod import;
pub mod keys;
pub mod operators;
pub mod programs;
pub mod switching;
pub mod telegram;
pub mod tuning;
pub mod vaulting;

pub use config::Config;
pub use error::{Field, KeyError, OpsError};

use operators::hashing::Hashing;
use seen::Seen;

/// What this half keeps in memory: permits for hashing operators' passwords, and who was seen in the last minute.
pub(crate) struct House {
    pub(crate) config: Config,
    pub(crate) hashing: Hashing,
    pub(crate) seen: Seen,
}

impl House {
    pub(crate) fn new(config: Config) -> Self {
        Self { config, hashing: Hashing::default(), seen: Seen::default() }
    }
}
