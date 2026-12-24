//! The whole console behind a real port: real sessions and codes, a real database, stand-ins for everything outside.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic, reason = "a test ends with the reason")]

mod console;
mod customers;
mod door;
mod enter;
mod eyes;
mod faults;
mod kept;
mod load;
mod log;
mod look;
mod money;
mod prices;
mod rights;
mod service;
mod stale;
mod today;
mod walk;
