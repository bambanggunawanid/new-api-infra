//! Load generator and soak test (95-gate.md, E46).
//!
//! ```text
//! cores 0 and 1                                      cores 2 and 3
//! customers (blance-client) ──► /v1/messages ──►  the old gateway, or blance-server
//! stand-in for the model    ◄────────────────────────┘  database on the real disk
//! ```
//!
//! Customers and model are in one process and read one clock, and the model writes into every event when it sent it. So the
//! time a gateway adds is measured for each event, not guessed from two averages.
//!
//! `crates/bench/compare.sh` compares the two gateways, `crates/bench/soak.sh` looks for leaks.
#![allow(
    clippy::expect_used,
    clippy::panic,
    clippy::unwrap_used,
    clippy::print_stdout,
    clippy::print_stderr,
    reason = "a measurement that fails must stop with the reason, and its numbers are what it is for"
)]
#![allow(clippy::cast_precision_loss, reason = "numbers for people")]

pub mod compare;
pub mod customers;
pub mod maker;
mod new;
mod old;
pub mod process;
pub mod report;
pub mod soak;
