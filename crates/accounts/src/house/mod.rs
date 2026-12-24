//! API keys, devices, tokens, Telegram links; operators, audit log, switches, the catalogue's writing side, import.
//!
//! * [`keys`]: what a customer does with API keys, on the website or with a token.
//! * [`programs`]: how the command line and the desktop app sign in; personal tokens; what a token may do.
//! * [`telegram`]: links to the bot.
//! * [`operators`]: who runs the service, how they sign in, and the fresh code that dangerous actions need.
//! * [`customers`], [`catalogue`], [`switching`], [`tuning`]: what operators do. Every change writes a line in their log.
//! * [`vaulting`]: the paper copy of the master key, and new data keys. [`import`]: accounts from the old gateway.

mod error;
pub(crate) mod events;
mod seen;
mod signs;
mod standing;

pub mod catalogue;
pub mod customers;
pub mod import;
pub mod keys;
pub mod operators;
pub mod programs;
pub(crate) mod switching;
pub mod telegram;
mod tuning;
pub mod vaulting;

pub use error::{Field, KeyError, OpsError};

use seen::Seen;

/// What this part keeps in memory: who was seen in the last minute, where keys were used in the last hour, and which session
/// made a key a moment ago.
#[derive(Default)]
pub(crate) struct House {
    pub(crate) seen: Seen,
    pub(crate) watch: signs::Watch,
    pub(crate) fresh: keys::FreshKeys,
}
