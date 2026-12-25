//! The database: one file, one writer, readers beside it, and everything about money.
//!
//! ```text
//! Store::write(|tx| …) ──► queue ──► writer thread: one transaction for all that wait, a savepoint for each
//!                                      COMMIT (on the disk) ──► snapshots, journal, live events ──► answers
//! Store::read(|c| …)  ──► up to 8 read-only connections on the blocking pool, one moment each
//! Store::{catalogue, settings, vault}: snapshots, at once new after a change here, within a second after one elsewhere
//! ```
//!
//! Several processes may work on one file: two servers in every deploy, and host commands. So nothing about money, keys or
//! switches is ever decided from memory.
//!
//! * [`ledger`]: balances, caps, reservations, settlements, credit. The only place that changes money.
//! * [`names`]: the closed lists of words in the tables. [`places`]: where sealed values belong.
//! * [`outbox`], [`signals`], [`leases`], [`live`], [`once`], [`refusals`], [`throttles`], [`jobs`], [`switches`],
//!   [`settings`], [`journal`], [`purge`]: what the crates above share.
//! * Everything else a crate needs, it asks with its own SQL through [`Tx`] and [`Conn`].

mod backup;
pub mod catalogue;
mod checkpoint;
mod compare;
mod conn;
mod connect;
pub mod endpoints;
mod error;
pub mod facts;
mod gate;
pub mod jobs;
pub mod journal;
pub mod leases;
pub mod ledger;
pub mod live;
mod lock;
mod migrate;
pub mod names;
pub mod once;
pub mod outbox;
pub mod places;
pub mod purge;
mod queue;
mod readers;
pub mod refusals;
pub mod ring;
mod rows;
pub mod settings;
mod settling;
mod shared;
pub mod signals;
mod store;
pub mod switches;
pub mod throttles;
#[cfg(feature = "trace")]
pub mod trace;
mod trouble;
mod watch;
mod writer;

// The tests inside this crate use the same small shop as those outside.
#[cfg(test)]
extern crate self as blance_store;
#[cfg(test)]
#[path = "../tests/it/common.rs"]
#[allow(dead_code, clippy::unwrap_used, clippy::panic, reason = "helpers for all tests, not every one is used here")]
mod common;

pub use backup::{Inspection, inspect};
pub use conn::{Conn, Tx};
pub use error::StoreError;
pub use migrate::APP_VERSION;
pub use settling::{Admitted, Running, Settling, Slot};
pub use store::{Options, Store, new_instance};
